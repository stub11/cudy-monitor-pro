'use strict';
// Regression for #71: use the real embedded UI with entirely synthetic,
// intercepted HTTP responses. Never contact GitHub, a router or an updater.
const assert=require('node:assert/strict');
const fs=require('node:fs');
const path=require('node:path');
const {chromium,webkit}=require('playwright');
const html=fs.readFileSync(path.join(__dirname,'../../cudy-monitor/web/index.html'),'utf8');
const host='http://monitor-qa.invalid';
const report=(latest,current,running,available,restart_required=false)=>({latest,current,running,available,restart_required,verified:true});
async function run(engine,label,options={}){
 const browser=await engine.launch({headless:true,...options});
 try{for(const width of [390,1440]){
  const page=await browser.newPage({viewport:{width,height:900}});
  const errors=[],mutations=[],outside=[];
  page.on('pageerror',e=>errors.push(String(e)));
  let running='1.3.0',updateMode='entware',statusCode=200,metadataCode=200,brokenJson=false;
  let metadata=report('1.3.1','1.3.0','1.3.0',true);
  await page.route('**/*',async r=>{
   const u=new URL(r.request().url()),method=r.request().method();
   if(u.origin!==host){outside.push(u.origin);return r.abort();}
   if(method!=='GET'){mutations.push(u.pathname);return r.abort();}
   if(u.pathname==='/')return r.fulfill({contentType:'text/html; charset=utf-8',body:html});
   if(u.pathname==='/api/auth/status')return r.fulfill({json:{enabled:false,state:'disabled'}});
   if(u.pathname==='/api/status')return r.fulfill({status:statusCode,json:statusCode===200?{
    version:running,update_mode:updateMode,update_actions_enabled:updateMode==='entware',auth_enabled:false,
    access_mode:'verified_lan',local_controls_available:true,local_nonce_required:true,
    device_inventory_access:'requires_auth',device_inventory_access_mode:'denied',
    service_actions_enabled:false,services_scan_status:'complete',services_manager:'entware',
    processes:[],network:[],cores:[],services:[],temps:[],cpu:1,mem_total:256,mem_used:32,
    telemetry:{cpu:'ok',memory:'ok'},uptime:100
   }:{error:'status unavailable'}});
   if(u.pathname==='/api/update/check')return brokenJson?r.fulfill({status:200,body:'invalid json'}):r.fulfill({status:metadataCode,json:metadata});
   if(u.pathname==='/api/history'||u.pathname==='/api/network-history')return r.fulfill({json:{points:[]}});
   return r.fulfill({status:503,json:{error:'synthetic unavailable'}});
  });
  await page.goto(host+'/?page=updates',{waitUntil:'domcontentloaded'});
  await page.waitForFunction(()=>el('online').textContent.includes('Работает')&&!pollBusy);
  const versions=async()=>Promise.all(['currentversion','runningversion','latestversion'].map(id=>page.locator('#'+id).textContent()));
  const check=async()=>{await page.evaluate(()=>checkUpdate());await page.waitForFunction(()=>!otaCheckInProgress);};
  const pollNow=async()=>{await page.waitForFunction(()=>!pollBusy);await page.evaluate(()=>poll());};
  const status=()=>page.locator('#updatestatus').textContent();
  const blocked=async()=>{assert.equal(await page.locator('#applyupdate').isDisabled(),true);assert.equal(await page.evaluate(()=>verifiedUpdateTarget),null);};

  // Polling alone gives no evidence about the installed binary or release channel.
  assert.deepEqual(await versions(),['—','1.3.0','—']);await blocked();
  await check();assert.deepEqual(await versions(),['1.3.0','1.3.0','1.3.1']);
  assert.equal(await page.locator('#applyupdate').isEnabled(),true);
  // A metadata failure following a successful check must clear stale information.
  metadataCode=503;metadata={error:'release metadata unavailable'};
  await check();assert.deepEqual(await versions(),['—','1.3.0','—']);await blocked();assert.match(await status(),/Не удалось проверить/u);
  metadataCode=200;metadata=report('1.3.0','1.3.0','1.3.0',false);
  await check();assert.match(await status(),/актуальная версия/u);await blocked();
  brokenJson=true;await check();assert.deepEqual(await versions(),['—','1.3.0','—']);assert.doesNotMatch(await status(),/актуальная версия/u);brokenJson=false;
  metadata={...report('1.3.1','1.3.0','1.3.0',true),verified:false};
  await check();assert.deepEqual(await versions(),['—','1.3.0','—']);await blocked();
  // Check of a mismatched native process: the next normal poll must not
  // overwrite the independently verified version on disk.
  updateMode='native_apk';metadata=report('1.3.1','1.3.1','1.3.0',false,true);
  await check();await blocked();assert.deepEqual(await versions(),['1.3.1','1.3.0','1.3.1']);
  assert.match(await status(),/Версии файла монитора и работающего процесса различаются/u);
  await pollNow();assert.deepEqual(await versions(),['1.3.1','1.3.0','1.3.1']);
  // Restart/change to another process invalidates the old values and action.
  running='1.3.1';await pollNow();assert.deepEqual(await versions(),['—','1.3.1','—']);await blocked();
  assert.match(await status(),/Проверьте обновления заново/u);
  metadataCode=503;metadata={error:'signed update channel not installed on this platform'};
  await check();assert.deepEqual(await versions(),['—','1.3.1','—']);await blocked();
  assert.doesNotMatch(await status(),/актуальная версия/u);
  // A channel reporting an older release cannot call the local version latest.
  updateMode='entware';metadataCode=200;metadata=report('1.3.0','1.3.1','1.3.1',false);
  await check();assert.deepEqual(await versions(),['1.3.1','1.3.1','1.3.0']);await blocked();
  assert.match(await status(),/новее подписанного канала/u);
  // Contradictory status with the latest claimed absent/available flag denies action.
  metadata=report('1.3.2','1.3.1','1.3.1',false);
  await check();assert.deepEqual(await versions(),['—','1.3.1','—']);await blocked();assert.match(await status(),/Несогласованные данные/u);
  metadata=report('1.3.2','1.3.1','1.3.1',true);await check();
  assert.equal(await page.locator('#applyupdate').isEnabled(),true);
  // Lost access/no fresh daemon reading clears all three, not just the button.
  statusCode=401;await pollNow();assert.deepEqual(await versions(),['—','—','—']);await blocked();
  assert.doesNotMatch(await status(),/актуальная версия|обновление доступно/u);
  statusCode=200;await pollNow();assert.deepEqual(await versions(),['—','1.3.1','—']);await blocked();
  assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth-document.documentElement.clientWidth)<=2);
  assert.deepEqual(mutations,[]);assert.deepEqual(outside,[]);assert.deepEqual(errors,[]);
  console.log('PASS '+label+' '+width+' issue #71: installed/running/channel separation, stale metadata, mismatch+poll, unavailable, downgrade, contradiction, authorization loss, no network/mutation');
  await page.close();
 }}finally{await browser.close();}
}
(async()=>{
 const options=process.env.CUDY_QA_CHROMIUM_PATH?{executablePath:process.env.CUDY_QA_CHROMIUM_PATH}:{};
 await run(chromium,'Chromium',options);
 if(process.env.CUDY_QA_CHROMIUM_ONLY!=='1')await run(webkit,'WebKit');
})().catch(e=>{console.error(e);process.exitCode=1;});
