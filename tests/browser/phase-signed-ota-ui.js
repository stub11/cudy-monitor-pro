'use strict';
// All metadata, signatures and mutations below are mocked synthetic protocol fixtures.
const assert=require('node:assert/strict');
const {chromium,webkit}=require('playwright');
const base=process.env.CUDY_BROWSER_TEST_URL||'http://127.0.0.1:8238';
async function run(engine,label){const browser=await engine.launch({headless:true});try{for(const width of [320,390,768,1440]){
 const page=await browser.newPage({viewport:{width,height:900}}),errors=[],requests=[],external=[];page.on('pageerror',e=>errors.push(String(e)));page.on('request',r=>{if(/^https?:/.test(r.url())&&!r.url().startsWith(base+'/'))external.push(r.url())});
 const actual=await(await page.request.get(base+'/api/status')).json();let local=true,auth=false,mode='verified_lan',updateMode='entware',capability=true,meta={latest:'1.3.1',current:'1.3.0',running:'1.3.0',available:true,restart_required:false,verified:true},prepareCode=200,postCode=409;
 await page.route('**/api/**',async r=>{const u=new URL(r.request().url()),path=u.pathname,h=r.request().headers(),method=r.request().method();
  if(path==='/api/auth/status')return r.fulfill({json:{enabled:auth,state:auth?'enabled':'disabled'}});
  if(path==='/api/status')return r.fulfill({json:{...actual,version:'1.3.0',access_mode:mode,auth_enabled:auth,local_controls_available:local,local_nonce_required:local,device_inventory_access:'requires_auth',device_inventory_access_mode:'denied',update_mode:updateMode,update_actions_enabled:capability}});
  if(path==='/api/update/check')return r.fulfill({json:meta});
  if(path==='/api/local/session'){requests.push([path,h]);return r.fulfill({json:{session_token:'synthetic-session',expires_sec:600}})};
  if(path==='/api/local/prepare'){requests.push([path,h]);return r.fulfill({status:prepareCode,json:prepareCode===200?{nonce:'synthetic-nonce',expires_sec:30}:{error:'signed target changed'}})};
  if(path==='/api/update/apply'){requests.push([path+u.search,h]);return r.fulfill({status:postCode,json:{error:'signed target changed; check again'}})};
  if(method!=='GET')throw Error('unexpected mutation '+path);return r.continue();
 });
 await page.goto(base+'/',{waitUntil:'domcontentloaded'});await page.waitForFunction(()=>accessFresh());await page.evaluate(()=>openPage('updates'));
 const check=async()=>{await page.locator('#checkupdate').click();await page.waitForFunction(()=>!el('checkupdate').disabled)};
 await check();assert.equal(await page.locator('#applyupdate').isEnabled(),true);assert.match(await page.locator('#updatestatus').textContent(),/Подписанное обновление доступно: 1\.3\.1/);
 // No unsigned marker, false marker and noncanonical version can ever enable apply.
 for(const invalid of [{...meta,verified:undefined},{...meta,verified:false},{...meta,latest:'1.03.1'},{...meta,latest:'1.3.1\n'},{...meta,latest:'1.3.1&x=y'}]){meta=invalid;await check();assert.equal(await page.locator('#applyupdate').isDisabled(),true);assert.equal(await page.evaluate(()=>verifiedUpdateTarget),null);assert.equal(requests.length,0);meta={latest:'1.3.1',current:'1.3.0',running:'1.3.0',available:true,restart_required:false,verified:true}}
 assert.equal(await page.locator('#nativeupdatecmd').count(),0);assert.equal(await page.locator('#copyupdatecmd').count(),0);
 updateMode='native_apk';await page.waitForFunction(()=>!pollBusy);await page.evaluate(()=>poll());await check();assert.equal(await page.locator('#applyupdate').isDisabled(),true);assert.match(await page.locator('#nativeupdatehelp').textContent(),/канал обновления APK через панель пока недоступен/);updateMode='entware';await page.waitForFunction(()=>!pollBusy);await page.evaluate(()=>poll());
 await check();await page.evaluate(()=>{window.confirm=()=>false});await page.locator('#applyupdate').click();assert.equal(requests.length,0);
 // The confirmed exact original version must be sent to local prepare and POST even if the cached candidate changes mid-dialog.
 await page.evaluate(()=>{window.confirm=message=>{window.confirmedMessage=message;verifiedUpdateTarget='1.3.2';return true}});await page.locator('#applyupdate').click();await page.waitForFunction(()=>!otaVerificationInProgress);assert.match(await page.evaluate(()=>window.confirmedMessage),/1\.3\.1/);assert.equal(requests.length,3);assert.equal(requests[1][1]['x-monitor-prepare-target'],'/api/update/apply?version=1.3.1');assert.equal(requests[2][0],'/api/update/apply?version=1.3.1');assert.equal(requests[2][1]['x-monitor-local-nonce'],'synthetic-nonce');assert.match(await page.locator('#updatestatus').textContent(),/Повторный запуск автоматически не выполняется/);assert.equal(await page.locator('#applyupdate').isDisabled(),true);
 // New check, prepare conflict only; no real mutation, no automatic retry.
 await check();prepareCode=409;const old=requests.length;await page.evaluate(()=>{window.confirm=()=>true});await page.locator('#applyupdate').click();await page.waitForFunction(()=>!otaVerificationInProgress);assert.equal(requests.length,old+2);assert.equal(requests.at(-1)[0],'/api/local/prepare');prepareCode=200;
 // A remote token-authorized action still uses the frozen version with no local nonce.
 auth=true;mode='authenticated';local=false;await page.evaluate(()=>sessionStorage.setItem('cm-access-key','synthetic-test-key'));await page.waitForFunction(()=>!pollBusy);await page.evaluate(()=>poll());await check();const prior=requests.length;await page.evaluate(()=>{window.confirm=()=>true});await page.locator('#applyupdate').click();await page.waitForFunction(()=>!otaVerificationInProgress);assert.equal(requests.length,prior+1);assert.equal(requests.at(-1)[0],'/api/update/apply?version=1.3.1');assert.equal(requests.at(-1)[1]['x-monitor-local-nonce'],undefined);assert.equal(requests.at(-1)[1]['x-monitor-token'],'synthetic-test-key');
 for(const theme of ['soft','dark']){await page.locator('[data-theme-choice="'+theme+'"]').click();assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth-document.documentElement.clientWidth)<=2);}
 assert.deepEqual(errors,[]);assert.deepEqual(external,[]);await page.close();console.log('PASS '+label+' '+width+' signed marker, native fail closed, exact target local/remote, 409 and no retry, geometry');
}}finally{await browser.close()}}
(async()=>{await run(chromium,'Chromium');await run(webkit,'WebKit')})().catch(e=>{console.error(e);process.exitCode=1});
