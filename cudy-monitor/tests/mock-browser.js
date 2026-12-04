// Synthetic telemetry for isolated UI screenshots only. Never included in the router binary.
(function(){
 const data={
   version:"1.2.0-preview",cpu:12.4,mem_total:486,mem_used:198,mem_cached:48,
   disk_total:14441,disk_used:208,disk_mount:"/opt",uptime:187457,monitor_rss_mb:1.15,
   cpu_mhz:1300,connections:1834,connections_max:65536,
   wan_iface:'eth2.4',wan_route_status:'main_ipv4_route',
   temps:[{name:"cpu-thermal",c:49.1}],
   cores:[{id:0,usage:10.2},{id:1,usage:15.3}],
   network:[{name:"eth2.4",rx:1351680,tx:225280},{name:"br0",rx:980000,tx:170000},{name:"ra9",rx:420000,tx:450000},{name:"ra1",rx:50000,tx:34000}],
   processes:[
    {name:"d2kd",pid:1050,mem:16,cpu:3.4},{name:"doqd",pid:895,mem:16,cpu:1.5},
    {name:"ndm",pid:420,mem:35,cpu:1.0},{name:"d2ktg",pid:1387,mem:10,cpu:0.8},
    {name:"nginx",pid:835,mem:7,cpu:0.3},{name:"cudy-monitor-pro",pid:2200,mem:1,cpu:0.1}],
   services:[{name:"D2K",detected:true,installed:true},{name:"DoQ",detected:true,installed:true},{name:"KeenKit",detected:false,installed:true}],
   service_actions_enabled:true
 };
 const discovered=[
  {id:'kmod_config',name:'kmod_config',desc:'kmod_config',category:'extra',manager:'entware',running:false,state:'oneshot',enabled:true,protected:false,daemon:false,pid:null,processes:0,ram_mb:0,cpu_pct:0,uptime_sec:null},
  {id:'dropbear',name:'dropbear',desc:'dropbear',category:'network',manager:'entware',running:true,state:'running',enabled:true,protected:true,daemon:true,pid:815,processes:1,ram_mb:5.8,cpu_pct:0,uptime_sec:35012},
  {id:'doqd',name:'doqd',desc:'DNS-over-QUIC forwarder',category:'d2k_doq',manager:'entware',running:true,state:'running',enabled:true,protected:true,daemon:true,pid:1180,processes:1,ram_mb:11.2,cpu_pct:0,uptime_sec:34997},
  {id:'doq-web',name:'doq-web',desc:'keenetic-doq web service',category:'d2k_doq',manager:'entware',running:true,state:'running',enabled:true,protected:false,daemon:true,pid:1186,processes:1,ram_mb:10.9,cpu_pct:0,uptime_sec:34997},
  {id:'lighttpd',name:'lighttpd',desc:'lighttpd',category:'extra',manager:'entware',running:false,state:'failed',enabled:true,protected:false,daemon:true,pid:null,processes:0,ram_mb:0,cpu_pct:0,uptime_sec:null},
  {id:'cudy-monitor',name:'cudy-monitor-pro',desc:'Cudy Monitor Pro',category:'system',manager:'entware',running:true,state:'running',enabled:true,protected:true,daemon:true,pid:1262,processes:1,ram_mb:1,cpu_pct:0.2,uptime_sec:34986},
  {id:'d2k',name:'d2k',desc:'d2k',category:'d2k_doq',manager:'entware',running:true,state:'running',enabled:true,protected:false,daemon:true,pid:2103,processes:4,ram_mb:55.7,cpu_pct:0,uptime_sec:20576}
 ];
 const servicesPayload={schema_version:1,manager:'entware',service_actions_enabled:true,services:discovered};
 if(window.location.search.includes('openwrt=1')){
   data.platform='OpenWrt';
   data.wan_iface='wan';
   data.model='Generic OpenWrt Test Device';
   data.network=[{name:'wan',rx:1100000,tx:60000},{name:'br-lan',rx:800000,tx:50000},{name:'wlan0',rx:250000,tx:30000}];
   data.services=[{name:'D2K',detected:false,installed:false},{name:'DoQ',detected:false,installed:false},{name:'KeenKit',detected:false,installed:false}];
   servicesPayload.manager='openwrt';
   servicesPayload.services=[
    {id:'dropbear',name:'dropbear',desc:'SSH server',category:'network',manager:'openwrt',running:true,state:'running',enabled:true,protected:true,daemon:true,pid:901,processes:1,ram_mb:4.2,cpu_pct:0,uptime_sec:86400},
    {id:'network',name:'network',desc:'Network configuration',category:'network',manager:'openwrt',running:true,state:'running',enabled:true,protected:false,daemon:true,pid:1024,processes:1,ram_mb:2.1,cpu_pct:0.1,uptime_sec:86400},
    {id:'cudy-monitor-pro',name:'cudy-monitor-pro',desc:'Cudy Monitor Pro',category:'system',manager:'openwrt',running:true,state:'running',enabled:true,protected:true,daemon:true,pid:2200,processes:1,ram_mb:1.1,cpu_pct:0.2,uptime_sec:3600}
   ];
 }else{
   data.platform='KeeneticOS';
   data.model='Cudy WBR3000UAX';
 }
 const samples=Array.from({length:80},(_,i)=>[i*10,12+7*Math.sin(i/6),40+Math.sin(i/15),49+Math.sin(i/9)]);
 const traffic=Array.from({length:90},(_,i)=>[i*2,400000+500000*(.5+.5*Math.sin(i/8)),50000+130000*(.5+.5*Math.cos(i/11))]);
 const original=window.fetch.bind(window);
 window.fetch=async function(url,options){
  const p=String(url);let payload;
  if(p.includes("/api/services"))payload=servicesPayload;
  else if(p.includes("/api/service/action-status"))payload={action:null};
  else if(p.includes("/api/service/"))payload={service:"mock",state:"ok",source:"mock",lines:["2026-12-04 10:00:00 mock log line"]};
  else if(p.includes("/api/status"))payload=data;
  else if(p.includes("/api/network-history"))payload={interface:"eth2.4",max_points:150,interval_sec:2,points:traffic};
  else if(p.includes("/api/history"))payload={max_points:1080,interval_sec:10,points:samples};
  else if(p.includes("/api/logs"))payload={source:"monitor",max_events:80,events:[[0,"Монитор запущен"],[60,"Состояние системы нормально"]]};
  else if(p.includes("/api/update/check"))payload={current:"1.2.0-preview",latest:"1.2.0-preview",available:false};
  else return original(url,options);
  return {ok:true,status:200,json:async()=>payload};
 };
})();
