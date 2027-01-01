'use strict';
// Synthetic protocol fixture; no real LAN claims, keys, or mutations.
const assert=require('node:assert/strict');
const {chromium,webkit}=require('playwright');
const base=process.env.CUDY_BROWSER_TEST_URL||'http://127.0.0.1:8238';
async function run(engine,label){
 const browser=await engine.launch({headless:true});try{
 for(const width of [320,390,768,1440]){
  const page=await browser.newPage({viewport:{width,height:900}}),errors=[],requests=[];page.on('pageerror',e=>errors.push(String(e)));page.on('dialog',d=>d.accept());
  const actual=await(await page.request.get(base+'/api/status')).json();let mode='verified_lan',local=true,auth=false,denied=0,nonceCode=200,postCode=200,mismatch=false,issued=0;
  const services=[{id:'sample',name:'sample',state:'running',running:true,enabled:true,protected:false,daemon:true,category:'extra',pid:42}];
  await page.route('**/api/**',async r=>{
   const u=new URL(r.request().url()),p=u.pathname,h=r.request().headers(),method=r.request().method();
   if(p==='/api/auth/status')return r.fulfill({json:{enabled:auth,state:auth?'enabled':'disabled'}});
   if(p==='/api/status')return denied?r.fulfill({status:denied,json:{error:'fixture denial'}}):r.fulfill({json:{...actual,access_mode:mode,auth_enabled:auth,local_controls_available:local,local_nonce_required:local,device_inventory_access:mode==='denied'?'requires_auth':'available',device_inventory_access_mode:mode,service_actions_enabled:true,services_scan_status:'complete',services_manager:'entware',services,update_actions_enabled:true}});
   if(p==='/api/devices')return r.fulfill({json:{schema_version:1,access_mode:mismatch?'authenticated':mode,availability:'partial',sample_age_sec:1,sources:{dhcp:'ok',arp:'ok',interfaces:'ok',wifi:'unavailable',ndm:'unavailable'},devices:[{id:'opaque-a',mac:'02:00:00:00:00:01',hostname:'Synthetic fixture',identity:'hostname_reported',hostname_source:'dhcp_lease',hostname_conflict:false,presence:'lease_only',addresses:[{address:'192.0.2.1',source:'dhcp_lease',state:'lease_unknown'}]}],topology:{nodes:[],links:[]}}});
   if(p==='/api/services')return r.fulfill({json:{services,scan_status:'complete',manager:'entware',service_actions_enabled:true}});
   if(p==='/api/local/session'){requests.push([p,method,h]);issued++;return r.fulfill({json:{session_token:'fixture-session-'+issued,expires_sec:600}})};
   if(p==='/api/local/prepare'){requests.push([p,method,h]);return r.fulfill({status:nonceCode,json:nonceCode===200?{nonce:'fixture-nonce',expires_sec:30}:{error:'fixture expired'}})};
   if(method==='POST'){requests.push([p+u.search,method,h]);if(p==='/api/auth/enable'){auth=true;mode='authenticated';return r.fulfill({json:{enabled:true,key:'synthetic-one-time-key'}})}if(p==='/api/auth/disable'){auth=false;mode='verified_lan';return r.fulfill({json:{enabled:false}})}return r.fulfill({status:postCode,json:{enabled:false}})};
   return r.continue();
  });
  await page.goto(base+'/',{waitUntil:'domcontentloaded'});await page.waitForFunction(()=>accessFresh()&&deviceSnapshot!==null);
  assert.equal(await page.evaluate(()=>hasDeviceToken()),false);assert.match(await page.locator('#accessstate').textContent(),/без ключа/);
  assert.equal(await page.evaluate(()=>servicesActionsEnabled),true);
  await page.evaluate(()=>openPage('settings'));assert.equal(await page.locator('#authenable').isEnabled(),true);
  for(const theme of ['soft','dark']){await page.locator('[data-theme-choice="'+theme+'"]').click();assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth-document.documentElement.clientWidth)<=2);}
  // Declined confirmation must emit no requests, then accepted exact local auth enable.
  await page.evaluate(()=>{window.confirm=()=>false});await page.locator('#authenable').click();assert.equal(requests.length,0);
  await page.evaluate(()=>{window.confirm=()=>true});await page.locator('#authenable').click();await page.waitForFunction(()=>accessProof?.mode==='authenticated'&&hasDeviceToken());
  assert.equal(requests.length,3);assert.equal(requests[0][2]['x-monitor-local-client'],'1');assert.equal(requests[1][2]['x-monitor-prepare-target'],'/api/auth/enable');assert.equal(requests[2][2]['x-monitor-local-nonce'],'fixture-nonce');assert.equal(requests[2][2]['x-monitor-page-origin'],base);assert.equal(await page.locator('#authnewkey').textContent(),'synthetic-one-time-key');
  await page.evaluate(()=>openPage('network'));assert.equal(await page.locator('#authnewkey').textContent(),'');await page.waitForFunction(()=>!pollBusy);await page.evaluate(()=>poll());await page.waitForFunction(()=>deviceAccessMode==='authenticated');
  // Authenticated LAN uses new session, action-specific nonce, exact bulk target, and valid token.
  const before=requests.length;await page.evaluate(()=>submitConfirmedAction('/api/services/bulk/restart?confirm=1&ids=sample','bulk-restart'));assert.equal(requests.length,before+3);assert.equal(requests[before][2]['x-monitor-token'],'synthetic-one-time-key');assert.equal(requests[before+1][2]['x-monitor-prepare-target'],'/api/services/bulk/restart?confirm=1&ids=sample');assert.equal(requests[before+2][0],'/api/services/bulk/restart?confirm=1&ids=sample');
  // The actual dialog freezes the exact name/ID set before confirmation. Same-count
  // substitution while the dialog is open must send the original list, then 409
  // aborts before the real POST. No automatic re-confirmation or mutation.
  await page.evaluate(()=>openPage('services'));await page.waitForFunction(()=>servicesCache.some(x=>x.id==='sample')&&!pollBusy);
  nonceCode=409;const raceBefore=requests.length;
  const frozen=await page.evaluate(async()=>{window.confirm=(message)=>{window.savedBulkMessage=message;servicesCache=servicesCache.map(s=>({...s,id:'substitute',name:'substitute'}));return true};await bulkServiceAction('restart');return window.savedBulkMessage});
  assert.match(frozen,/sample/);assert.doesNotMatch(frozen,/substitute/);assert.equal(requests.length,raceBefore+1);assert.equal(requests.at(-1)[0],'/api/local/prepare');assert.equal(requests.at(-1)[2]['x-monitor-prepare-target'],'/api/services/bulk/restart?confirm=1&ids=sample');assert.match(await page.locator('#serviceactionstatus').textContent(),/не подтверждено/);
  nonceCode=200;const invalidBefore=requests.length;
  for(const ids of [['bad/id'],['bad\n'],['sample','sample'],Array.from({length:21},(_,i)=>'id'+i)]){
    const result=await page.evaluate(async ids=>{window.confirm=()=>{throw Error('must not ask')};servicesCache=ids.map(id=>({id,name:id,protected:false,daemon:true,state:'running',running:true}));await bulkServiceAction('restart');return el('serviceactionstatus').textContent},ids);assert.match(result,/неполон, неоднозначен или превышает/);assert.equal(requests.length,invalidBefore);
  }
  assert.equal(await page.evaluate(()=>canonicalBulkIds(['b','A','a'])),'A,a,b');
  await page.evaluate(()=>{window.confirm=()=>true});await page.waitForFunction(()=>!pollBusy);await page.evaluate(()=>poll());
  // A refused/expired prepare must not submit or retry the mutation.
  nonceCode=403;const n=requests.length;assert.equal(await page.evaluate(async()=>{try{await submitConfirmedAction('/api/service/sample/stop','stop');return false}catch(_){return true}}),true);assert.ok(requests.length===n+1||requests.length===n+2);assert.equal(requests.at(-1)[0],'/api/local/prepare');nonceCode=200;
  await page.waitForFunction(()=>!pollBusy);await page.evaluate(()=>poll());
  // Unknown/unsupported mutation cannot even mint a nonce.
  const no=requests.length;assert.equal(await page.evaluate(async()=>{try{await submitConfirmedAction('/api/packages/remove','remove');return false}catch(_){return true}}),true);assert.equal(requests.length,no);
  // Remote authenticated is token-only and existing backend capability gate.
  local=false;await page.waitForFunction(()=>!pollBusy);await page.evaluate(()=>poll());const rcount=requests.length;await page.evaluate(()=>submitConfirmedAction('/api/service/sample/disable','disable'));assert.equal(requests.length,rcount+1);assert.equal(requests.at(-1)[2]['x-monitor-local-nonce'],undefined);assert.equal(requests.at(-1)[2]['x-monitor-token'],'synthetic-one-time-key');
  // Remote token bulk path is also the precise frozen manifest; a server-side
  // conflict is displayed and no second mutation is attempted.
  postCode=409;const remoteBefore=requests.length;await page.evaluate(async()=>{window.confirm=()=>true;await bulkServiceAction('restart')});assert.equal(requests.length,remoteBefore+1);assert.equal(requests.at(-1)[0],'/api/services/bulk/restart?confirm=1&ids=sample');assert.equal(requests.at(-1)[2]['x-monitor-local-nonce'],undefined);assert.match(await page.locator('#serviceactionstatus').textContent(),/не подтверждено/);postCode=200;
  // Re-enter verified LAN, then auth disable clears token and returns local no-key.
  local=true;await page.waitForFunction(()=>!pollBusy);await page.evaluate(()=>poll());await page.evaluate(()=>openPage('settings'));await page.locator('#authdisable').click();await page.waitForFunction(()=>accessProof?.mode==='verified_lan'&&!hasDeviceToken());
  await page.evaluate(()=>openPage('network'));await page.waitForFunction(()=>deviceAccessMode==='verified_lan'&&!deviceBusy);mismatch=true;await page.evaluate(()=>loadDeviceInventory(true));assert.equal(await page.evaluate(()=>deviceSnapshot===null),true);mismatch=false;
  for(const status of [401,403,503]){denied=status;await page.waitForFunction(()=>!pollBusy);await page.evaluate(()=>poll());assert.equal(await page.evaluate(()=>accessProof===null&&deviceSnapshot===null),true);const old=requests.length;assert.equal(await page.evaluate(async()=>{try{await submitConfirmedAction('/api/service/sample/stop','stop');return false}catch(_){return true}}),true);assert.equal(requests.length,old);denied=0;await page.waitForFunction(()=>!pollBusy);await page.evaluate(()=>poll());}
  assert.deepEqual(errors,[]);await page.close();console.log('PASS '+label+' '+width+' local read, confirmation protocol, auth transitions, remote token, expiry/denial and two theme geometry');
 }
 }finally{await browser.close()}
}
(async()=>{await run(chromium,'Chromium');await run(webkit,'WebKit')})().catch(e=>{console.error(e);process.exitCode=1});
