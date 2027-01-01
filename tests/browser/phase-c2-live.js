'use strict';
// Actual HTTP + DOM against a debug-only synthetic kernel root. No route mocks.
const assert=require('node:assert/strict');
const fs=require('node:fs/promises');
const os=require('node:os');
const path=require('node:path');
const net=require('node:net');
const {spawn}=require('node:child_process');
const {chromium,webkit}=require('playwright');
const binary=path.resolve(process.argv[2]||'cudy-monitor/target/debug/cudy-monitor-pro');
async function port(){const s=net.createServer();await new Promise(r=>s.listen(0,'127.0.0.1',r));const n=s.address().port;await new Promise(r=>s.close(r));return n}
async function run(engine,label){
 const root=await fs.mkdtemp(path.join(os.tmpdir(),'monitor-live-c2-'));
 const write=async(p,v)=>{const t=path.join(root,p);await fs.mkdir(path.dirname(t),{recursive:true});await fs.writeFile(t+'.new',v);await fs.rename(t+'.new',t)};
 const p=await port(),base='http://127.0.0.1:'+p;
 let server,browser,timer,idle=90;
 const cpu=()=>write('proc/stat',`cpu 10 0 0 ${idle} 0 0 0 0\ncpu0 10 0 0 ${idle} 0 0 0 0\n`);
 const memory=(available)=>write('proc/meminfo','MemTotal: 1048576 kB\nMemAvailable: '+available+' kB\n');
 try{
  await cpu();await memory(1048576);
  await write('proc/self/stat','101 (fixture monitor) S 0 0 0 0 0 0 0 0 0 0 10 0\n');
  await write('proc/self/status','VmRSS: 0 kB\n');
  await write('proc/self/exe','fixture binary');
  await write('proc/monitor-df','fs 10240 1034 9206 11% /overlay\n');
  await fs.mkdir(path.join(root,'init'));
  server=spawn(binary,[],{env:{...process.env,CUDY_MONITOR_BIND:'127.0.0.1:'+p,CUDY_MONITOR_NATIVE_APK:'1',CUDY_MONITOR_TELEMETRY_FIXTURE:root,CUDY_MONITOR_AUTH_FILE:path.join(root,'auth'),CUDY_MONITOR_SERVICE_DIR:path.join(root,'init'),CUDY_MONITOR_SERVICE_ACTIONS:'0',CUDY_MONITOR_UPDATE_ACTIONS:'0'},stdio:'ignore'});
  for(let i=0;i<60;i++){try{if((await fetch(base+'/health')).ok)break}catch{};await new Promise(r=>setTimeout(r,100))}
  timer=setInterval(()=>{idle+=10;cpu().catch(()=>{})},250);
  browser=await engine.launch({headless:true});
  const page=await browser.newPage({viewport:{width:390,height:844}});
  const errors=[];const mutations=[];page.on('pageerror',e=>errors.push(String(e)));page.on('request',r=>{if(r.method()!=='GET')mutations.push(r.url())});
  await page.goto(base+'/',{waitUntil:'domcontentloaded'});
  await page.waitForFunction(()=>document.querySelector('#monitorcpu').textContent==='0.0%');
  assert.equal(await page.locator('#monitorrss').textContent(),'0.00 МиБ');
  assert.equal(await page.locator('#monitordisk').textContent(),'14 Б');
  assert.equal(await page.locator('#disk').textContent(),'10.1%');
  assert.match(await page.locator('#monitor-alerts-status').textContent(),/Нет активных предупреждений по трём проверкам/);
  await memory(1);
  const ram=page.locator('[data-alert-id="high_ram"]');
  await ram.waitFor({state:'visible',timeout:12000});
  assert.match(await ram.locator('summary').textContent(),/Активно/);
  await ram.locator('summary').click();
  assert.match(await ram.locator('.monitor-alert-detail').textContent(),/Причина не установлена/);
  assert.match(await ram.locator('.monitor-alert-detail').textContent(),/100/);
  assert.match(await ram.locator('.monitor-alert-detail').textContent(),/\/proc\/meminfo/);
  assert.match(await ram.locator('.monitor-alert-detail').textContent(),/только просмотр/);
  // A real source loss must not produce recovery or a fake zero.
  await fs.unlink(path.join(root,'proc/meminfo'));
  await fs.unlink(path.join(root,'proc/self/status'));
  await page.waitForFunction(()=>document.querySelector('[data-alert-id="high_ram"] summary')?.textContent.includes('Не подтверждено')&&document.querySelector('#monitorrss').textContent==='Нет данных');
  assert.match(await page.locator('#mem').textContent(),/Нет данных/);
  await memory(1048576);
  await page.waitForFunction(()=>document.querySelector('[data-alert-id="high_ram"] summary')?.textContent.includes('Восстановлено'),{},{timeout:12000});
  assert.equal(await ram.getAttribute('open'),'');
  await ram.locator('button').click();
  assert.equal(await page.locator('#processes').isVisible(),true);
  assert.deepEqual(mutations,[]);
  assert.deepEqual(errors,[]);
  console.log('PASS '+label+' actual backend/DOM: measured zero, precise disk, confirmed RAM alert, unavailable source, recovery, safe navigation');
 }finally{
  if(timer)clearInterval(timer);
  if(browser)await browser.close();
  if(server&&server.exitCode===null){server.kill();await new Promise(r=>server.once('exit',r))}
  await fs.rm(root,{recursive:true,force:true});
 }
}
(async()=>{await run(chromium,'Chromium');await run(webkit,'WebKit')})().catch(e=>{console.error(e);process.exitCode=1});
