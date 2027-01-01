'use strict';
// Actual HTTP+DOM over a debug-only synthetic journal/kernel root; no mocks,
// no real router or host log reads, no mutation or external calls.
const assert=require('node:assert/strict');
const fs=require('node:fs/promises');
const os=require('node:os');
const path=require('node:path');
const net=require('node:net');
const {spawn}=require('node:child_process');
const {chromium,webkit}=require('playwright');
const binary=path.resolve(process.argv[2]||'cudy-monitor/target/debug/cudy-monitor-pro');
async function port(){const s=net.createServer();await new Promise(r=>s.listen(0,'127.0.0.1',r));const n=s.address().port;await new Promise(r=>s.close(r));return n;}
async function run(engine,label){
 const root=await fs.mkdtemp(path.join(os.tmpdir(),'monitor-live-diagnostics-'));
 const write=async(p,v)=>{const t=path.join(root,p);await fs.mkdir(path.dirname(t),{recursive:true});await fs.writeFile(t+'.new',v);await fs.rename(t+'.new',t);};
 const p=await port(),base='http://127.0.0.1:'+p,header='Iface Destination Gateway Flags RefCnt Use Metric Mask MTU Window IRTT\n';
 let server,browser;const log='proc/monitor-diagnostics-log',route='proc/net/route';
 const initial=['daemon.err dnsmasq: synthetic-private-marker historical one','daemon.err dnsmasq: synthetic-private-marker historical two'];
 const bogus=['unstructured quote daemon.err dnsmasq: synthetic-private-marker false one','daemon.info other: quotes daemon.err dnsmasq: synthetic-private-marker false two'];
 const wan=['daemon.err netifd: synthetic-private-marker new first','daemon.err netifd: synthetic-private-marker new second'];
 const dns=['daemon.err dnsmasq: synthetic-private-marker new one','daemon.err dnsmasq: synthetic-private-marker new two'];
 try{
  await write(log,initial.join('\n')+'\n');await write(route,header+'fixturewan 00000000 00000000 0001 0 0 1 00000000 0 0 0\n');
  await fs.mkdir(path.join(root,'init'));
  server=spawn(binary,[],{env:{...process.env,CUDY_MONITOR_BIND:'127.0.0.1:'+p,CUDY_MONITOR_NATIVE_APK:'1',CUDY_MONITOR_TELEMETRY_FIXTURE:root,CUDY_MONITOR_AUTH_FILE:path.join(root,'auth'),CUDY_MONITOR_SERVICE_DIR:path.join(root,'init'),CUDY_MONITOR_SERVICE_ACTIONS:'0',CUDY_MONITOR_UPDATE_ACTIONS:'0'},stdio:'ignore'});
  for(let i=0;i<60;i++){try{if((await fetch(base+'/health')).ok)break;}catch{}await new Promise(r=>setTimeout(r,100));}
  browser=await engine.launch({headless:true});const page=await browser.newPage({viewport:{width:390,height:844}});
  const errors=[],mutations=[],external=[];page.on('pageerror',e=>errors.push(String(e)));page.on('request',r=>{if(r.method()!=='GET')mutations.push(r.url());if(/^https?:/.test(r.url())&&!r.url().startsWith(base+'/'))external.push(r.url());});
  await page.goto(base+'/',{waitUntil:'domcontentloaded'});
  await page.waitForFunction(()=>document.querySelector('#monitor-diagnostics-facts')?.textContent.includes('Основной маршрут найден'));
  await page.waitForFunction(async()=>{const r=await fetch('/api/status');return (await r.json()).alerts?.diagnostics?.logs?.quality==='ok';},{},{timeout:12000,polling:250});
  const warning=kind=>page.locator(`[data-alert-id="${kind}"]`);
  assert.equal(await warning('reported_dns_errors').count(),0);
  await write(log,[...initial,...bogus,...wan].join('\n')+'\n');
  await warning('reported_network_errors').waitFor({state:'visible',timeout:15000});
  assert.equal(await warning('reported_dns_errors').count(),0,'quoted severity must not generate a DNS alert');
  await write(log,[...initial,...bogus,...wan,...dns].join('\n')+'\n');
  const observed=warning('reported_dns_errors');await observed.waitFor({state:'visible',timeout:15000});
  assert.match(await observed.locator('summary').textContent(),/Активно/);await observed.locator('summary').click();
  assert.match(await observed.locator('.monitor-alert-facts').textContent(),/Новые сообщения уровня ошибки2.*Окно наблюдения120 с/s);
  assert.match(await observed.locator('.monitor-alert-cause').textContent(),/Причина не установлена/);
  assert.doesNotMatch(await page.locator('#monitor-alerts').textContent(),/synthetic-private-marker/);
  const status=await (await page.request.get(base+'/api/status')).json();assert.doesNotMatch(JSON.stringify(status.alerts),/synthetic-private-marker/);assert.equal(status.alerts.diagnostics.dns.reachability,'unavailable');
  await write(route,header);await page.waitForFunction(()=>document.querySelector('#monitor-diagnostics-facts')?.textContent.includes('Основной маршрут не найден'));
  await fs.unlink(path.join(root,log));await page.waitForFunction(()=>document.querySelector('[data-alert-id="reported_dns_errors"] summary')?.textContent.includes('Не подтверждено'),{},{timeout:15000});
  assert.equal(await observed.getAttribute('open'),'');assert.doesNotMatch(await observed.textContent(),/Восстановлено/);assert.match(await page.locator('#monitor-diagnostics-facts').textContent(),/Доступность интернета не измерялась/);
  assert.deepEqual(errors,[]);assert.deepEqual(mutations,[]);assert.deepEqual(external,[]);
  console.log('PASS '+label+' actual diagnostic API/DOM: baseline, quoted severity rejected, confirmed counts, missing route, unavailable source not recovery, no raw text or mutations');
 }finally{if(browser)await browser.close();if(server&&server.exitCode===null){server.kill();await new Promise(r=>server.once('exit',r));}await fs.rm(root,{recursive:true,force:true});}
}
(async()=>{await run(chromium,'Chromium');await run(webkit,'WebKit');})().catch(e=>{console.error(e);process.exitCode=1;});
