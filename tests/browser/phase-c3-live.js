'use strict';
// Actual authenticated HTTP + DOM against debug-only synthetic kernel sources.
// All IPs are RFC5737 documentation addresses; MACs locally administered.
const assert=require('node:assert/strict');
const fs=require('node:fs/promises');
const os=require('node:os');
const path=require('node:path');
const net=require('node:net');
const {spawn,execFile}=require('node:child_process');
const {promisify}=require('node:util');
const exec=promisify(execFile);
const {chromium,webkit}=require('playwright');
const binary=path.resolve(process.argv[2]||'cudy-monitor/target/debug/cudy-monitor-pro');
async function port(){const s=net.createServer();await new Promise(r=>s.listen(0,'127.0.0.1',r));const n=s.address().port;await new Promise(r=>s.close(r));return n}
async function run(engine,label){
 const root=await fs.mkdtemp(path.join(os.tmpdir(),'monitor-live-c3-'));
 const write=async(p,v)=>{const t=path.join(root,p);await fs.mkdir(path.dirname(t),{recursive:true});await fs.writeFile(t,v)};
 const p=await port(),base='http://127.0.0.1:'+p;
 let server,browser;
 const env={...process.env,CUDY_MONITOR_BIND:'127.0.0.1:'+p,CUDY_MONITOR_NATIVE_APK:'1',CUDY_MONITOR_TELEMETRY_FIXTURE:root,CUDY_MONITOR_AUTH_FILE:path.join(root,'auth'),CUDY_MONITOR_SERVICE_DIR:path.join(root,'init'),CUDY_MONITOR_SERVICE_ACTIONS:'0',CUDY_MONITOR_UPDATE_ACTIONS:'0'};
 try{
  const expiry=Math.floor(Date.now()/1000)+3600;
  await write('proc/net/arp','IP address       HW type     Flags       HW address            Mask     Device\n192.0.2.31 0x1 0x2 02:00:00:00:00:31 * br-test\n192.0.2.33 0x1 0x2 02:00:00:00:00:33 * uplink\n');
  await write('tmp/dhcp.leases',`${expiry} 02:00:00:00:00:31 192.0.2.31 fixture-phone *\n${expiry} 02:00:00:00:00:32 192.0.2.32 fixture-lease-only *\n`);
  await write('proc/net/route','Iface Destination Gateway Flags RefCnt Use Metric Mask MTU Window IRTT\nuplink 00000000 010200C0 0003 0 0 1 00000000 0 0 0\n');
  for(const n of ['br-test','uplink','eth-test']){await write(`sys/class/net/${n}/operstate`,'up');await write(`sys/class/net/${n}/carrier`,'1')}
  await fs.symlink('../br-test',path.join(root,'sys/class/net/eth-test/master'));
  await fs.mkdir(path.join(root,'init'));
  server=spawn(binary,[],{env,stdio:'ignore'});
  for(let i=0;i<60;i++){try{if((await fetch(base+'/health')).ok)break}catch{};await new Promise(r=>setTimeout(r,100))}
  browser=await engine.launch({headless:true});const page=await browser.newPage({viewport:{width:390,height:844}});
  const errors=[],external=[],mutations=[];let calls=0;
  page.on('pageerror',()=>errors.push('browser page error'));page.on('request',r=>{if(!r.url().startsWith(base+'/'))external.push('unexpected external request');if(r.method()!=='GET')mutations.push('unexpected write');if(r.url()===base+'/api/devices')calls++;});
  await page.goto(base+'/',{waitUntil:'domcontentloaded'});
  await page.waitForFunction(()=>document.querySelector('#online').textContent.includes('Работает'));
  assert.equal(calls,0,'disabled auth must never query private inventory');
  assert.match(await page.locator('#overview-device-status').textContent(),/авторизац/);
  const result=await exec(binary,['--enable-auth'],{env});const token=result.stdout.trim();assert.equal(token.length,64);
  await page.evaluate(key=>sessionStorage.setItem('cm-access-key',key),token);
  await page.waitForFunction(()=>!pollBusy);await page.evaluate(()=>poll());
  await page.waitForFunction(()=>deviceSnapshot!==null&&!deviceBusy);
  assert.ok(calls>0,'actual private request after verified auth');
  await page.evaluate(()=>openPage('network'));
  await page.waitForFunction(()=>document.querySelector('#device-cards').textContent.includes('fixture-phone'));
  const cards=await page.locator('#device-cards').innerText();
  assert.match(cards,/fixture-phone/);assert.match(cards,/fixture-lease-only/);assert.match(cards,/Устройство без имени/);
  assert.match(cards,/Кеше ARP|кеше ARP/);assert.match(cards,/DHCP-аренда/);
  const topology=await page.locator('#network-topology-content').innerText();
  assert.match(topology,/br-test/);assert.match(topology,/uplink/);
  const rendered=await page.evaluate(()=>({devices:deviceSnapshot.devices.length,nodes:deviceSnapshot.nodes.length,links:deviceSnapshot.links.length,leaseOnly:deviceSnapshot.devices.find(d=>d.hostname==='fixture-lease-only')}));
  assert.equal(rendered.devices,3);assert.ok(rendered.nodes>=7);assert.ok(rendered.links>=5);assert.equal(rendered.leaseOnly.presence,'lease_only');
  const named=page.locator('.device-card').filter({hasText:'fixture-phone'}).first().locator('details[data-device-id]');
  await named.locator('summary').click();
  assert.ok((await named.innerText()).includes('192.0.2.31'),'authorized details expose only synthetic address');
  await page.locator('#device-search').fill('fixture-phone');
  // Hold a real authorized HTTP response, then invalidate the credential before
  // delivering it. The late private response must not repaint a revoked UI.
  await page.waitForFunction(()=>!deviceBusy);
  let release,captured;const ready=new Promise(r=>captured=r),gate=new Promise(r=>release=r);
  await page.route('**/api/devices',async route=>{try{const response=await route.fetch();captured(response.status());await gate;await route.fulfill({response})}catch{captured(0)}});
  const pending=page.evaluate(()=>loadDeviceInventory(true));
  assert.equal(await Promise.race([ready,new Promise((_,reject)=>setTimeout(()=>reject(new Error('Timed out waiting for actual device response')),8000))]),200,'captured actual authenticated HTTP response');
  try{
   await fs.writeFile(path.join(root,'auth'),'invalid-credential');
   await page.waitForFunction(()=>!pollBusy);await page.evaluate(()=>poll());
   await page.waitForFunction(()=>deviceSnapshot===null&&document.querySelector('#device-cards').textContent===''&&document.querySelector('#network-topology-content').textContent==='');
  }finally{release();await pending.catch(()=>{});await page.unroute('**/api/devices')}
  assert.equal(await page.evaluate(()=>deviceSnapshot===null&&deviceOpenIds.size===0),true,'late response must not restore private cache');
  assert.equal(await page.locator('#device-search').inputValue(),'');assert.equal(await page.locator('#overview-topology-content').textContent(),'');
  assert.deepEqual(errors,[]);assert.deepEqual(external,[]);assert.deepEqual(mutations,[]);
  console.log('PASS '+label+' actual auth gate, passive source names/topology, lease-only distinction, source loss and late HTTP response purge private DOM/cache, no external or mutation requests');
 }finally{
  if(browser)await browser.close();
  if(server&&server.exitCode===null){server.kill();await new Promise(r=>server.once('exit',r))}
  await fs.rm(root,{recursive:true,force:true});
 }
}
(async()=>{await run(chromium,'Chromium');await run(webkit,'WebKit')})().catch(e=>{console.error(e.message);process.exitCode=1});
