'use strict';
// Actual authenticated HTTP+DOM negative race against a debug-only loopback
// signed-protocol fixture; no real updater, no accepted rollback or network.
const assert=require('node:assert/strict');
const fs=require('node:fs/promises');
const os=require('node:os');
const path=require('node:path');
const net=require('node:net');
const {spawn,execFile}=require('node:child_process');
const {promisify}=require('node:util');
const {chromium,webkit}=require('playwright');
const exec=promisify(execFile),binary=path.resolve(process.argv[2]||'cudy-monitor/target/debug/cudy-monitor-pro');
async function port(){const s=net.createServer();await new Promise(r=>s.listen(0,'127.0.0.1',r));const n=s.address().port;await new Promise(r=>s.close(r));return n;}
const shellQuote=s=>"'"+s.replace(/'/g,"'\\''")+"'";
async function run(engine,label){
 const root=await fs.mkdtemp(path.join(os.tmpdir(),'monitor-live-rollback-'));
 const folder=path.join(root,'opt/share/cudy-monitor');await fs.mkdir(folder,{recursive:true});await fs.mkdir(path.join(root,'init'));
 const current=(await exec(binary,['--version'])).stdout.trim().split(/\s+/).at(-1);const [major,minor]=current.split('.').map(Number);
 const previous=minor?`${major}.${minor-1}.99`:'0.0.1', changed='0.0.0';
 await fs.writeFile(path.join(folder,'fixture-target'),`${current} ${current}\n`);
 await fs.writeFile(path.join(folder,'fixture-rollback-target'),`${previous} ${current}\n`);
 await fs.writeFile(path.join(folder,'update.protocol'),'monitor-signed-inbox-v1\n',{mode:0o600});
 await fs.writeFile(path.join(folder,'update.sh'),`#!/bin/sh\nbase=${shellQuote(folder)}\ncase "$1" in\n--protocol) printf '%s\\n' monitor-signed-inbox-v1;;\n--check) cat "$base/fixture-target";;\n--rollback-check) cat "$base/fixture-rollback-target";;\n--rollback|--apply) printf executed > "$base/unexpected-action";;\n*) exit 1;;\nesac\n`,{mode:0o700});
 const p=await port(),base='http://127.0.0.1:'+p,env={...process.env,CUDY_MONITOR_BIND:'127.0.0.1:'+p,CUDY_MONITOR_NATIVE_APK:'0',CUDY_MONITOR_TELEMETRY_FIXTURE:root,CUDY_MONITOR_AUTH_FILE:path.join(root,'auth'),CUDY_MONITOR_SERVICE_DIR:path.join(root,'init'),CUDY_MONITOR_SERVICE_ACTIONS:'0',CUDY_MONITOR_UPDATE_ACTIONS:'1'};
 let server,browser;
 try{
  const token=(await exec(binary,['--enable-auth'],{env})).stdout.trim();assert.equal(token.length,64);
  server=spawn(binary,[],{env,stdio:'ignore'});for(let i=0;i<60;i++){try{if((await fetch(base+'/health')).ok)break;}catch{}await new Promise(r=>setTimeout(r,100));}
  browser=await engine.launch({headless:true});const page=await browser.newPage({viewport:{width:390,height:844}});
  const errors=[],posts=[],external=[];page.on('pageerror',()=>errors.push('browser page error'));page.on('request',r=>{if(r.method()!=='GET')posts.push(r.url().slice(base.length));if(!r.url().startsWith(base+'/'))external.push('unexpected external request');});
  await page.goto(base+'/',{waitUntil:'domcontentloaded'});await page.evaluate(key=>sessionStorage.setItem('cm-access-key',key),token);await page.waitForFunction(()=>!pollBusy);await page.evaluate(()=>poll());
  await page.waitForFunction(()=>accessProof?.mode==='authenticated'&&!accessProof.local&&accessProof.updates);
  await page.evaluate(()=>openPage('updates'));await page.locator('#checkrollback').click();await page.waitForFunction(()=>!document.querySelector('#applyrollback').disabled);
  assert.match(await page.locator('#rollbackstatus').textContent(),new RegExp(previous.replaceAll('.','\\.')));
  // Mutate only the synthetic approved-pair file while the actual browser
  // confirmation is open. The API must reject the originally shown version.
  page.once('dialog',async dialog=>{await fs.writeFile(path.join(folder,'fixture-rollback-target'),`${changed} ${current}\n`);await dialog.accept();});
  const response=page.waitForResponse(r=>r.url().startsWith(base+'/api/update/rollback?')&&r.request().method()==='POST');
  await page.locator('#applyrollback').click();assert.equal((await response).status(),409);
  await page.waitForFunction(()=>document.querySelector('#rollbackstatus')?.textContent.includes('не выполняется'));
  assert.equal(await page.locator('#applyrollback').isDisabled(),true);
  assert.deepEqual(posts,[`/api/update/rollback?current=${current}&previous=${previous}`]);
  const status=await (await page.request.get(base+'/api/status',{headers:{'X-Monitor-Token':token}})).json();assert.equal(status.version,current);
  await assert.rejects(fs.access(path.join(folder,'unexpected-action')));assert.deepEqual(errors,[]);assert.deepEqual(external,[]);
  console.log('PASS '+label+' actual signed rollback API/DOM original displayed pair, 409 after synthetic replacement, no retry or apply/rollback marker');
 }finally{if(browser)await browser.close();if(server&&server.exitCode===null){server.kill();await new Promise(r=>server.once('exit',r));}await fs.rm(root,{recursive:true,force:true});}
}
(async()=>{await run(chromium,'Chromium');await run(webkit,'WebKit');})().catch(e=>{console.error(e);process.exitCode=1;});
