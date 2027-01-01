const fs=require('node:fs'),vm=require('node:vm'),assert=require('node:assert/strict');
const html=fs.readFileSync(process.argv[2]||'base/cudy-monitor/web/index.html','utf8');
const begin=html.indexOf('const availableTemps='),end=html.indexOf("el('mem').textContent=",begin);
assert(begin>=0&&end>begin);const code=html.slice(begin,end);
function render(d){let m=new Map();const el=k=>{if(!m.has(k))m.set(k,{textContent:'',hidden:new Set(),classList:{toggle:(name,val)=>{if(val)m.get(k).hidden.add(name);else m.get(k).hidden.delete(name)}}});return m.get(k)};vm.runInNewContext(code,{d,quality:d.telemetry,el});return k=>m.get(k)}
let a=render({temps:[{name:'hwmon:hwmon0:temp1 [hwmon0:temp1]',c:47},{name:'hwmon:hwmon1:temp1 [hwmon1:temp1]',c:47}],cpu_temp:null,wifi_temp:null,telemetry:{temperature:'ok'}});
assert.equal(a('temp').textContent,'47.0 °C');assert.equal(a('cputemp').textContent,'Нет данных');assert.equal(a('wifitemp').textContent,'Нет данных');assert.equal(a('tempring').hidden.has('sensor-unavailable'),false);
let actual=render({temps:[{name:'hwmon:mt7915_phy0:temperature [hwmon0:temp1]',c:47},{name:'hwmon:mt7915_phy1:temperature [hwmon1:temp1]',c:47}],cpu_temp:null,wifi_temp:47,telemetry:{temperature:'ok'}});
assert.equal(actual('temp').textContent,'47.0 °C');assert.equal(actual('cputemp').textContent,'Нет данных');assert.equal(actual('wifitemp').textContent,'47.0 °C');
let b=render({temps:[],cpu_temp:null,wifi_temp:null,telemetry:{temperature:'unavailable'}});assert.equal(b('temp').textContent,'Нет датчика');assert.equal(b('tempring').hidden.has('sensor-unavailable'),true);
let c=render({temps:[],cpu_temp:null,wifi_temp:null,telemetry:{temperature:'invalid'}});assert.equal(c('temp').textContent,'Некорректные данные');assert.equal(c('tempring').hidden.has('sensor-unavailable'),true);
console.log('PASS actual embedded JS: 47.0 C generic sensor shown; anonymous roles unknown; known mt7915 PHYs Wi-Fi only; missing/invalid ring hidden (11 rendering assertions, isolated DOM stub)');
