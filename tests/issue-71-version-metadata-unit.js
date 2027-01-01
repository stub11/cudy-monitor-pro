'use strict';
// Execute the actual embedded UI check and observation functions in a tiny,
// deterministic VM, with no browser/server/toolchain dependency. The separate
// browser test covers the real DOM and periodic poll integration in CI.
const assert=require('node:assert/strict');
const fs=require('node:fs');
const path=require('node:path');
const vm=require('node:vm');
const html=fs.readFileSync(process.argv[2]||path.join(__dirname,'../cudy-monitor/web/index.html'),'utf8');
const start=html.indexOf('function canonicalUpdateVersion('),end=html.indexOf('async function waitForRunningVersion(',start);
assert.ok(start>=0&&end>start,'embedded updater functions');
const ids=['currentversion','runningversion','latestversion','settingsversion','sidebarversion','applyupdate','updatestatus','checkupdate','checkrollback','applyrollback','rollbackstatus','rollbackprevious'];
for(const id of ids)assert.ok(html.includes('id="'+id+'"'),'expected actual DOM node '+id);
const nodes=Object.fromEntries(ids.map(id=>[id,{textContent:'—',disabled:true}]));
let requests=[],responses=[],access=true,cases=0;
const context=vm.createContext({
 el:id=>{assert.ok(nodes[id],id);return nodes[id];},
 observeAccess:d=>{access=d.access_mode==='verified_lan'&&d.auth_enabled===false;},
 accessFresh:()=>access,
 fetch:async(url,options)=>{
  assert.equal(options.cache,'no-store');requests.push(url);
  assert.ok(responses.length,'unexpected fetch '+url);
  const item=responses.shift();
  if(item instanceof Error)throw item;
  return {ok:item.status===200,status:item.status,json:async()=>{if(item.data instanceof Error)throw item.data;return item.data;}};
 }
});
vm.runInContext(html.slice(start,end),context);
const evalUi=code=>vm.runInContext(code,context);
const versions=()=>['currentversion','runningversion','latestversion'].map(id=>nodes[id].textContent);
function live(version='1.3.0',extra={}){return {status:200,data:{version,update_mode:'entware',update_actions_enabled:true,access_mode:'verified_lan',auth_enabled:false,...extra}};}
function meta(latest='1.3.1',current='1.3.0',running=current,available=true,restart_required=false,extra={}){return {status:200,data:{latest,current,running,available,restart_required,verified:true,...extra}};}
function observe(version){context.input=version;evalUi('observeRunningVersion(input)');}
function blocked(){assert.equal(nodes.applyupdate.disabled,true);assert.equal(evalUi('verifiedUpdateTarget'),null);}
async function check(list){
 requests=[];responses=[...list];await evalUi('checkUpdate()');
 assert.equal(responses.length,0,'all expected fixture calls consumed');
 assert.equal(evalUi('otaCheckInProgress'),false);assert.equal(nodes.checkupdate.disabled,false);
 assert.equal(nodes.checkrollback.disabled,false);
 assert.equal(requests[0],'/api/update/check');
 assert.ok(requests.length<=2&&requests.every(x=>['/api/update/check','/api/status'].includes(x)));
 cases++;
}
(async()=>{
 // A status observation is not an installed binary or release observation.
 observe('1.3.0');assert.deepEqual(versions(),['—','1.3.0','—']);blocked();
 await check([meta(),live()]);assert.deepEqual(versions(),['1.3.0','1.3.0','1.3.1']);
 assert.equal(nodes.applyupdate.disabled,false);assert.equal(evalUi('verifiedUpdateTarget'),'1.3.1');

 // Every failed/malformed/unsigned channel response after a good check clears
 // both independently checked values and any authorization to apply.
 for(const bad of [{status:403,data:{error:'forbidden'}},{status:429,data:{error:'rate limited'}},
  {status:503,data:{error:'signed metadata unavailable'}},new Error('offline'),
  {status:200,data:new Error('bad json')},{status:200,data:null},meta('1.3.1','1.3.0','1.3.0',true,false,{verified:false})]){
  await check([meta(),live()]);await check([bad]);
  assert.deepEqual(versions(),['—','1.3.0','—']);blocked();assert.match(nodes.updatestatus.textContent,/Не удалось проверить/u);assert.doesNotMatch(nodes.updatestatus.textContent,/актуальная версия/u);
 }

 // A metadata failure is not an equal version; equality must be verified.
 await check([meta('1.3.0','1.3.0','1.3.0',false),live()]);blocked();assert.match(nodes.updatestatus.textContent,/актуальная версия/u);
 await check([{status:503,data:{error:'metadata unavailable'}}]);assert.deepEqual(versions(),['—','1.3.0','—']);blocked();assert.doesNotMatch(nodes.updatestatus.textContent,/актуальная версия/u);

 // The old displayed release vanishes before a new asynchronous check resolves.
 await check([meta(),live()]);let release;
 context.fetch=(url,options)=>new Promise(resolve=>{assert.equal(url,'/api/update/check');assert.equal(options.cache,'no-store');release=()=>resolve({ok:false,status:503,json:async()=>({error:'metadata unavailable'})});});
 const pending=evalUi('checkUpdate()');assert.deepEqual(versions(),['—','1.3.0','—']);blocked();assert.equal(nodes.checkupdate.disabled,true);
 release();await pending;assert.equal(nodes.checkupdate.disabled,false);
 // Reinstall the same fixture implementation, not a production substitute.
 context.fetch=async(url,options)=>{assert.equal(options.cache,'no-store');requests.push(url);assert.ok(responses.length);const item=responses.shift();if(item instanceof Error)throw item;return {ok:item.status===200,status:item.status,json:async()=>{if(item.data instanceof Error)throw item.data;return item.data;}};};
 cases++;

 // After failed OpenWrt update the installed binary and running process
 // differ; a normal status poll must not overwrite the disk version.
 for(const newest of ['1.3.1','1.3.2']){
  await check([meta(newest,'1.3.1','1.3.0',false,true),live('1.3.0',{update_mode:'native_apk',update_actions_enabled:false})]);
  assert.deepEqual(versions(),['1.3.1','1.3.0',newest]);blocked();
  assert.match(nodes.updatestatus.textContent,/Версии файла монитора и работающего процесса различаются/u);
  observe('1.3.0');assert.deepEqual(versions(),['1.3.1','1.3.0',newest]);
 }
 observe('1.3.1');assert.deepEqual(versions(),['—','1.3.1','—']);blocked();assert.match(nodes.updatestatus.textContent,/Проверьте обновления заново/u);
 await check([{status:503,data:{error:'signed update channel not installed on this platform'}}]);assert.deepEqual(versions(),['—','1.3.1','—']);blocked();

 // Contradictory claims, stale signed process information, and malformed
 // version strings deny the action and never present a release as current.
 for(const bad of [
  meta('1.3.2','1.3.1','1.3.1',false),
  meta('1.3.2','1.3.1','1.3.0',true,true),
  meta('1.3.2','1.3.1','1.3.0',false,false),
  meta('1.3.2','1.3.0','1.3.0',true),
  meta('1.03.2','1.3.1','1.3.1',true),
  meta('1.3.2','broken','1.3.1',false,true),
  meta('1.3.2','1.3.1','1.3.1',true,true),
  meta('1.3.2','1.3.1','1.3.1',true,false,{restart_required:null})
 ]){
  await check([bad,live('1.3.1')]);assert.deepEqual(versions(),['—','1.3.1','—']);blocked();assert.match(nodes.updatestatus.textContent,/Несогласованные данные/u);
 }
 // A lower release is not evidence that the disk is an official latest release.
 await check([meta('1.3.0','1.3.1','1.3.1',false),live('1.3.1')]);blocked();
 assert.deepEqual(versions(),['1.3.1','1.3.1','1.3.0']);assert.match(nodes.updatestatus.textContent,/новее подписанного канала/u);
 for(const bad of [{status:401,data:{error:'unauthorized'}},{status:503,data:{error:'offline'}},new Error('offline'),{status:200,data:new Error('json')},live('malformed')]){
  await check([meta('1.3.2','1.3.1','1.3.1',true),live('1.3.1')]);assert.equal(nodes.applyupdate.disabled,false);
  await check([meta('1.3.2','1.3.1','1.3.1',true),bad]);assert.deepEqual(versions(),['—','—','—']);blocked();
  observe('1.3.1');assert.deepEqual(versions(),['—','1.3.1','—']);blocked();
 }
 await check([meta('1.3.2','1.3.1','1.3.1',true),live('1.3.1')]);observe(null);assert.deepEqual(versions(),['—','—','—']);blocked();
 // Verify the live-poll entry point delegates to the same logic and never
 // directly writes the installed version.
 const poll=html.slice(html.indexOf('async function poll(){'),html.indexOf('function formatRate',html.indexOf('async function poll(){'))>0?html.indexOf('function formatRate',html.indexOf('async function poll(){')):html.indexOf('async function fetchNetworkHistory',html.indexOf('async function poll(){')));
 assert.ok(poll.includes('observeRunningVersion(d.version)'));
 assert.ok(poll.includes('observeRunningVersion(null)'));
 assert.ok(!poll.includes("el('currentversion').textContent="),'live poll must not equate executing and installed versions');
 console.log('PASS issue #71: '+cases+' deterministic actual UI checks, metadata loss/contradictions, native mismatch, fresh process observation and fail-closed controls');
})().catch(error=>{console.error(error);process.exitCode=1;});
