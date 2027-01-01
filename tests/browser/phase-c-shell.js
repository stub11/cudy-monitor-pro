'use strict';
// Phase C.1 shell regression: real browsers against the isolated read-only instance.
const assert=require('node:assert/strict');
const {chromium,webkit}=require('playwright');
const path=require('node:path');
const base=process.env.CUDY_BROWSER_TEST_URL||'http://127.0.0.1:8238';
const pages=['overview','processes','services','network','storage','logs','settings','updates'];
const sizes=[[320,720],[390,844],[768,1024],[840,390],[1280,800],[1440,900]];
const output=process.env.CUDY_PHASE_C_SCREENSHOTS;
async function run(engine,label){
 const browser=await engine.launch({headless:true});
 try{
 for(const [width,height] of sizes){
  const ctx=await browser.newContext({viewport:{width,height},deviceScaleFactor:1});
  const page=await ctx.newPage();const errors=[];page.on('pageerror',e=>errors.push(String(e)));
  try{
   await page.goto(base+'/',{waitUntil:'domcontentloaded'});
   await page.waitForFunction(()=>document.querySelector('#online').textContent.includes('Работает'));
   assert.equal(await page.locator('html').getAttribute('data-theme'),'soft');
   const own=await page.locator('.own-resource-strip').textContent();
   const longStatus=await page.evaluate(()=>{const e=document.getElementById('cpu'),prev=e.textContent;e.textContent='Накопление данных';const card=e.closest('.kpi');const fits=card.scrollWidth<=card.clientWidth+2;e.textContent=prev;return fits});assert.ok(longStatus,label+' '+width+' long unavailable/warming state wraps inside KPI');
   assert.match(own,/Ресурсы Monitor Pro/);assert.match(own,/CPU/);assert.match(own,/бинарник/);
   assert.match(await page.locator('#monitorrss').textContent(),/^(?:\d+\.\d+ МиБ|Нет данных)$/);
   for(const theme of ['soft','dark']){
    await page.locator('[data-theme-choice="'+theme+'"]').click();
    assert.equal(await page.locator('html').getAttribute('data-theme'),theme);
    assert.equal(await page.locator('[data-theme-choice="'+theme+'"]').getAttribute('aria-pressed'),'true');
    for(const id of pages){
     const toggle=page.locator('#menutoggle');if(await toggle.isVisible())await toggle.click();
     await page.locator('nav [data-page="'+id+'"]').click();
     const dims=await page.evaluate(()=>({w:document.documentElement.clientWidth,scroll:document.documentElement.scrollWidth,kpis:[...document.querySelectorAll('.kpi')].filter(e=>e.getBoundingClientRect().height>0).map(e=>[e.scrollWidth,e.clientWidth]),shortcuts:(()=>{const nav=document.querySelector('.quick-nav');if(!nav||!nav.getBoundingClientRect().width)return true;const r=nav.getBoundingClientRect();return [...nav.querySelectorAll('button')].every(b=>{const x=b.getBoundingClientRect();return x.left>=r.left-1&&x.right<=r.right+1})})(),current:document.querySelector('nav [aria-current=page]')?.dataset.page,visible:[...document.querySelectorAll('.page')].filter(e=>getComputedStyle(e).display!=='none').map(e=>e.id)}));
     assert.ok(dims.scroll<=dims.w+2,label+' '+theme+' '+width+' '+id+' overflow '+(dims.scroll-dims.w));
     assert.deepEqual(dims.visible,[id]);assert.equal(dims.current,id);
     if(id==='overview'){assert.equal(dims.kpis.length,5);assert.ok(dims.shortcuts,label+' '+theme+' '+width+' shortcut clipping');assert.ok(dims.kpis.every(([scroll,w])=>scroll<=w+2),label+' '+theme+' '+width+' KPI overflow: '+JSON.stringify(dims.kpis));if(output&&label==='Chromium'&&[390,1440].includes(width))await page.screenshot({path:path.join(output,theme+'-'+width+'.png'),fullPage:true});}else if(output&&label==='Chromium'&&width===1440&&['processes','services','settings','updates'].includes(id))await page.screenshot({path:path.join(output,theme+'-'+width+'-'+id+'.png'),fullPage:true});
    }
   }
   // Theme selection is browser-local and persists a reload.
   await page.reload({waitUntil:'domcontentloaded'});assert.equal(await page.locator('html').getAttribute('data-theme'),'dark');
   if(await page.locator('#menutoggle').isVisible()){await page.locator('#menutoggle').click();assert.equal(await page.locator('#monitor-sidebar').evaluate(e=>e.inert),false);await page.keyboard.press('Escape');assert.equal(await page.locator('#monitor-sidebar').evaluate(e=>e.inert),true);assert.equal(await page.locator('#menutoggle').evaluate(e=>e===document.activeElement),true)}
   // Validate absence/error representation independently of the real cloud fixture.
   if(width===390){const actual=await (await page.request.get(base+'/api/status')).json();await page.route('**/api/status',r=>r.fulfill({status:200,json:{...actual,monitor_rss_mb:null,monitor_resources:actual.monitor_resources?{...actual.monitor_resources,rss_mb:null,quality:{...actual.monitor_resources.quality,rss:'unavailable'}}:undefined}}));await page.evaluate(()=>poll());assert.equal(await page.locator('#monitorrss').textContent(),'Нет данных');await page.unroute('**/api/status');await page.route('**/api/status',r=>r.fulfill({status:401,body:'{}'}));await page.evaluate(()=>poll());assert.equal(await page.locator('#monitorrss').textContent(),'Нет свежих данных');assert.equal(await page.locator('#applyupdate').isDisabled(),true);await page.unroute('**/api/status');}
   assert.deepEqual(errors,[],label+' '+width+' browser errors');
   console.log('PASS '+label+' '+width+'x'+height+' both themes, all eight routes, resource strip, persisted preference and drawer');
  }finally{await ctx.close()}
 }
 }finally{await browser.close()}
}
(async()=>{await run(chromium,'Chromium');await run(webkit,'WebKit')})().catch(e=>{console.error(e);process.exitCode=1});
