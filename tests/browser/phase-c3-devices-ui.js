'use strict';
// C3 private inventory fixtures. RFC 5737 addresses and locally administered synthetic MACs only.
const assert=require('node:assert/strict');
const {chromium,webkit}=require('playwright');
const path=require('node:path');
const base=process.env.CUDY_BROWSER_TEST_URL||'http://127.0.0.1:8238';
const output=process.env.CUDY_PHASE_C3_SCREENSHOTS;
const fixture={
 schema_version:1,access_mode:'authenticated',sample_age_sec:1,availability:'partial',sources:{dhcp:'ok',arp:'ok',interfaces:'ok',wifi:'unavailable',ndm:'unavailable'},
 devices:[
 {id:'opaque-a',mac:'02:00:00:00:00:01',hostname:'Тестовый ноутбук',hostname_source:'dhcp_lease',display_name:'Тестовый ноутбук',identity:'hostname_reported',hostname_conflict:false,addresses:[{address:'192.0.2.10',source:'dhcp_lease',state:'leased',lease_expires_sec:1893456000},{address:'192.0.2.10',source:'arp',state:'neighbor_cached'}],interfaces:[{name:'br-test',source:'arp',scope:'unknown'}],presence:'neighbor_cached',last_seen_sec:null,lease_expires_sec:1893456000,lease_time_quality:'valid'},
 {id:'opaque-b',mac:'02:00:00:00:00:02',hostname:null,hostname_source:null,display_name:'Устройство без имени',identity:'unknown',hostname_conflict:false,addresses:[{address:'198.51.100.20',source:'dhcp_lease',state:'lease_unknown'}],interfaces:[],presence:'lease_only',last_seen_sec:null,lease_expires_sec:null,lease_time_quality:'unknown'},
 {id:'opaque-c',mac:'02:00:00:00:00:03',hostname:'Не выбирать имя',hostname_source:'dhcp_lease',display_name:'Устройство без имени',identity:'unknown',hostname_conflict:true,addresses:[{address:'203.0.113.30',source:'arp',state:'static_arp'}],interfaces:[{name:'eth-test',source:'arp',scope:'default_route'}],presence:'neighbor_cached',last_seen_sec:null,lease_expires_sec:null,lease_time_quality:'not_applicable'}
 ],
 topology:{nodes:[{id:'router',kind:'router',label:'Роутер'},{id:'iface:br-test',kind:'interface',label:'br-test',operstate:'up',carrier:true},{id:'iface:eth-test',kind:'interface',label:'eth-test',operstate:'up',carrier:true},{id:'opaque-a',kind:'device',label:'Тестовый ноутбук'},{id:'opaque-b',kind:'device',label:'02:00:00:00:00:02'},{id:'opaque-c',kind:'device',label:'Не выбирать имя'}],links:[{from:'router',to:'iface:br-test',relation:'has_interface',source:'kernel_interface',state:'observed'},{from:'iface:br-test',to:'iface:eth-test',relation:'kernel_master',source:'kernel_master',state:'observed'},{from:'iface:br-test',to:'opaque-a',relation:'neighbor_cache',source:'arp_neighbor',state:'observed'},{from:'iface:eth-test',to:'opaque-c',relation:'neighbor_cache',source:'arp_neighbor',state:'observed'}]}
};
const sizes=[[320,720],[390,844],[768,1024],[1440,900]];
async function run(engine,label){
 const browser=await engine.launch({headless:true});
 try{for(const [width,height] of sizes){
  const context=await browser.newContext({viewport:{width,height},deviceScaleFactor:1});
  const page=await context.newPage();const errors=[],external=[];page.on('pageerror',e=>errors.push(String(e)));page.on('request',r=>{if(/^https?:/.test(r.url())&&!r.url().startsWith(base+'/'))external.push(r.url())});
  try{
   const actual=await(await context.request.get(base+'/api/status')).json();let authorized=false,inventoryStatus=200,data=structuredClone(fixture),calls=0;
   await page.route('**/api/auth/status',r=>r.fulfill({json:{enabled:authorized,state:authorized?'enabled':'disabled'}}));
   await page.route('**/api/status',r=>r.fulfill({json:{...actual,auth_enabled:authorized,access_mode:authorized?'authenticated':'local_maintenance',device_inventory_access_mode:authorized?'authenticated':'denied',local_controls_available:false,local_nonce_required:false,device_inventory_access:authorized?'available':'requires_auth'}}));
   await page.route('**/api/devices',r=>{calls++;return r.fulfill(inventoryStatus===200?{status:200,json:data}:{status:inventoryStatus,json:{error:'fixture denied'}})});
   await page.goto(base+'/',{waitUntil:'domcontentloaded'});
   await page.waitForFunction(()=>document.querySelector('#online').textContent.includes('Работает'));
   assert.equal(calls,0,'no private endpoint when auth disabled');assert.match(await page.locator('#overview-device-status').textContent(),/авторизац/);assert.equal(await page.locator('#overview-topology-content').isVisible(),false);
   authorized=true;await page.evaluate(()=>sessionStorage.setItem('cm-access-key','synthetic-test-key'));
   await page.waitForFunction(()=>!pollBusy);await page.evaluate(()=>poll());await page.waitForFunction(()=>deviceSnapshot!==null&&!deviceBusy);
   assert.equal(calls,1);assert.equal(await page.locator('#overview-topology-content .topology-desktop .topo-node').count(),6);
   // Exact source names, never trust arbitrary device-node labels or conflicting hostname.
   const topoText=await page.locator('#overview-topology-content').textContent();assert.match(topoText,/Тестовый ноутбук/);assert.doesNotMatch(topoText,/02:00:00:00:00:02|Не выбирать имя/);
   if(await page.locator('#menutoggle').isVisible())await page.locator('#menutoggle').click();await page.locator('nav [data-page="network"]').click();
   await page.waitForFunction(()=>document.querySelector('#device-list-panel').classList.contains('hidden')===false);
   assert.equal(await page.locator('.device-card').count(),3);assert.match(await page.locator('#device-source-summary').textContent(),/Wi-Fi: Недоступен/);
   assert.match(await page.locator('#device-cards').textContent(),/Последнее появление: нет подтверждённой отметки/);
   assert.equal(await page.locator('details[data-device-id="opaque-a"] dd').first().isVisible(),false);
   await page.locator('details[data-device-id="opaque-a"] summary').click();const expanded=await page.locator('details[data-device-id="opaque-a"]').evaluate(e=>({card:e.closest('.device-card').getBoundingClientRect().width,grid:e.closest('.device-grid').getBoundingClientRect().width}));assert.ok(Math.abs(expanded.card-expanded.grid)<=2,'expanded device uses full row');assert.equal(await page.locator('details[data-device-id="opaque-a"]').getAttribute('open'),'');
   assert.match(await page.locator('details[data-device-id="opaque-a"]').textContent(),/192\.0\.2\.10/);assert.match(await page.locator('details[data-device-id="opaque-a"]').textContent(),/02:00:00:00:00:01/);
   await page.locator('#device-search').fill('198.51.100.20');assert.equal(await page.locator('.device-card').count(),1);await page.locator('#device-search').fill('');
   await page.locator('#device-filter').selectOption('named');assert.equal(await page.locator('.device-card').count(),1);await page.locator('#device-filter').selectOption('all');
   assert.equal(await page.locator('details[data-device-id="opaque-a"]').getAttribute('open'),'','disclosure retained through search/filter');
   for(const theme of ['soft','dark']){
    await page.locator('[data-theme-choice="'+theme+'"]').click();
    const geometry=await page.evaluate(()=>{const root=document.documentElement,p=document.querySelector('#device-list-panel'),t=document.querySelector('#network-topology-content');return {overflow:root.scrollWidth-root.clientWidth,devices:p.scrollWidth-p.clientWidth,topology:t.scrollWidth-t.clientWidth};});
    assert.ok(geometry.overflow<=2&&geometry.devices<=2&&geometry.topology<=2,label+' '+theme+' '+width+' '+JSON.stringify(geometry));
    assert.equal(await page.locator('#network-topology-content .topology-mobile').isVisible(),width<=950);
    if(output&&label==='Chromium'&&[390,1440].includes(width))await page.screenshot({path:path.join(output,theme+'-synthetic-network-'+width+'.png'),fullPage:true});
   }
   await page.waitForFunction(()=>!deviceBusy);data={...structuredClone(fixture),sample_age_sec:31,availability:'stale'};await page.locator('#device-refresh').click();await page.waitForFunction(()=>deviceSnapshot?.sample_age_sec===31&&!deviceBusy);
   assert.match(await page.locator('#network-device-status').textContent(),/устарели/);assert.equal(await page.locator('details[data-device-id="opaque-a"]').getAttribute('open'),'');
   // Fail closed on actual forbidden device endpoint and remove every private value.
   await page.locator('#device-search').fill('192.0.2.10');inventoryStatus=403;await page.locator('#device-refresh').click();await page.waitForFunction(()=>document.querySelector('#network-device-status').textContent.includes('403'));
   assert.equal(await page.locator('#device-list-panel').isVisible(),false);assert.equal(await page.locator('#device-cards').textContent(),'');assert.equal(await page.locator('#network-topology-content').textContent(),'');assert.equal(await page.locator('#device-search').inputValue(),'');
   assert.equal(await page.locator('#device-auth-settings').isVisible(),true);assert.equal(await page.evaluate(()=>deviceSnapshot===null&&deviceOpenIds.size===0),true);
   authorized=false;const before=calls;await page.waitForFunction(()=>!pollBusy);await page.evaluate(()=>poll());assert.equal(calls,before,'disabled auth never requests inventory');
   // Re-authorization then freshness lapse purges the DOM and private cache, before a new network read.
   inventoryStatus=200;data=structuredClone(fixture);authorized=true;await page.waitForFunction(()=>!pollBusy);await page.evaluate(()=>poll());await page.waitForFunction(()=>deviceAccessVerified&&!deviceBusy);await page.evaluate(()=>loadDeviceInventory(true));await page.waitForFunction(()=>deviceSnapshot!==null&&!deviceBusy);
   await page.evaluate(()=>{deviceVerifiedAt=Date.now()-16000;verifyDevicePrivacy()});assert.equal(await page.evaluate(()=>deviceSnapshot===null&&deviceOpenIds.size===0),true);assert.equal(await page.locator('#device-cards').textContent(),'');
   if(width===390){
    const reauthorize=async()=>{authorized=true;await page.waitForFunction(()=>!pollBusy);await page.evaluate(()=>poll());await page.waitForFunction(()=>deviceAccessVerified&&!deviceBusy);await page.evaluate(()=>loadDeviceInventory(true));};
    inventoryStatus=200;data=structuredClone(fixture);await reauthorize();await page.waitForFunction(()=>deviceSnapshot!==null);
    // Unrelated same-origin protected API 401 purges immediately, before the next status poll.
    assert.equal(await page.evaluate(()=>protectedSameOriginApi('/api/logs?source=monitor')&&protectedSameOriginApi(new URL('/api/logs',location.href))&&!protectedSameOriginApi('/api/auth/status')&&!protectedSameOriginApi('/health')&&!protectedSameOriginApi('https://example.test/api/logs')),true);
    let unrelatedStatus=403;
    const unrelated=route=>route.fulfill({status:unrelatedStatus,json:{error:'fixture rejection'}});
    await page.route('**/api/logs?source=monitor',unrelated);
    const publicAuth=route=>route.fulfill({status:401,json:{error:'fixture public status'}});
    await page.route('**/api/auth/status',publicAuth);
    const ignored=await page.evaluate(async()=>{const wasBusy=pollBusy;pollBusy=true;try{await fetch('/api/auth/status');await fetch('/api/logs?source=monitor');return deviceSnapshot!==null;}finally{pollBusy=wasBusy}});assert.equal(ignored,true,'public status 401 and protected 403 do not falsely invalidate proof');
    await page.unroute('**/api/auth/status',publicAuth);
    unrelatedStatus=401;
    const immediatelyPurged=await page.evaluate(async()=>{const wasBusy=pollBusy;pollBusy=true;try{const before=lastPollAttempt;const r=await fetch('/api/logs?source=monitor');return r.status===401&&lastPollAttempt===before&&deviceSnapshot===null&&deviceOpenIds.size===0&&el('device-cards').textContent===''&&el('network-topology-content').textContent==='';}finally{pollBusy=wasBusy}});assert.equal(immediatelyPurged,true);
    await page.unroute('**/api/logs?source=monitor',unrelated);await reauthorize();await page.waitForFunction(()=>deviceSnapshot!==null);
    // A denied token and invalid authorization must not leave the previous private DOM.
    for(const code of [401,503]){inventoryStatus=code;await page.evaluate(()=>loadDeviceInventory(true));assert.equal(await page.evaluate(()=>deviceSnapshot===null&&deviceOpenIds.size===0),true);assert.equal(await page.locator('#device-cards').textContent(),'');inventoryStatus=200;await reauthorize();await page.waitForFunction(()=>deviceSnapshot!==null);}
    data={...structuredClone(fixture),schema_version:99};await page.evaluate(()=>loadDeviceInventory(true));assert.equal(await page.evaluate(()=>deviceSnapshot===null),true);assert.equal(await page.locator('#network-topology-content').textContent(),'');
    data=structuredClone(fixture);await page.evaluate(()=>loadDeviceInventory(true));await page.waitForFunction(()=>deviceSnapshot!==null);
    // Even an implementation that ignores AbortSignal cannot repaint private data after proof is revoked.
    const race=await page.evaluate(async fixture=>{const original=window.fetch;let resolve;window.fetch=(url,options)=>url==='/api/devices'?new Promise(r=>resolve=r):original(url,options);const pending=loadDeviceInventory(true);try{revokeDeviceAccess('unauthorized');resolve({ok:true,status:200,json:async()=>fixture});await pending;return deviceSnapshot===null&&el('device-cards').textContent===''&&el('network-topology-content').textContent===''}finally{window.fetch=original}},fixture);assert.equal(race,true);
    await reauthorize();await page.waitForFunction(()=>deviceSnapshot!==null);
    await page.evaluate(()=>{Object.defineProperty(document,'hidden',{value:true,configurable:true});document.dispatchEvent(new Event('visibilitychange'));delete document.hidden});
    assert.equal(await page.evaluate(()=>deviceSnapshot===null&&deviceOpenIds.size===0),true);assert.equal(await page.locator('#device-cards').textContent(),'');
   }
   assert.deepEqual(external,[],'no external request');assert.deepEqual(errors,[]);
   console.log('PASS '+label+' '+width+'x'+height+' auth-gated inventory, exact reported names, source/lease/cache distinction, RFC5737 fixture, filters, topology, both themes, geometry, 403/auth-stale purge and no external links');
  }finally{await context.close()}
 }}finally{await browser.close()}
}
(async()=>{await run(chromium,'Chromium');await run(webkit,'WebKit')})().catch(e=>{console.error(e);process.exitCode=1});
