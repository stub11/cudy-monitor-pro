mod identity;
mod health;
mod diagnostics;
mod bounded_command;
mod signed_update;
mod devices;
mod lan_access;
mod local_actions;
use std::{collections::{HashMap,VecDeque},fs,io::{Read,Write},os::unix::fs::{OpenOptionsExt,PermissionsExt},net::{TcpListener,TcpStream},process::Command,sync::{mpsc::{sync_channel,TrySendError},Arc,Mutex},thread,time::{Duration,Instant}};
const PAGE:&str=include_str!("../web/index.html");
static SERVICE_BUSY:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);
static UPDATE_BUSY:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);
#[derive(Clone,Default)] struct Cpu { total:u64,idle:u64 }
#[derive(Clone,Default)] struct Net { rx:u64,tx:u64 }
#[derive(Clone)] struct Sample {sec:u64,cpu:Option<f64>,ram:Option<f64>,temp:Option<f64>,cpu_temp:Option<f64>,wifi_temp:Option<f64>}
#[derive(Clone)] struct NetSample {sec:u64,rx:f64,tx:f64}
const NETWORK_POINTS:usize=150; // last five minutes at two-second intervals
const HISTORY_POINTS:usize=1080; // 3 hours at one sample per 10 seconds
#[derive(Clone)]
struct ServiceAction {id:u64,name:String,verb:String,state:String,detail:String}
struct State {device_cache:Arc<Mutex<devices::DeviceCache>>,service_action:Option<ServiceAction>,cpu:Option<Cpu>,core_ticks:Vec<(usize,Cpu)>,current_cores:Vec<(usize,Option<f64>)>,events:VecDeque<(u64,String)>,own_resources:health::OwnResources,alerts:health::Alerts,diagnostics:diagnostics::Diagnostics,disk_reading:DiskReading,disk_at:Instant,pid_ticks:HashMap<u64,u64>,pid_usage:HashMap<u64,f64>,nets:HashMap<String,Net>,last:Instant,history_at:Instant,boot:Instant,history:VecDeque<Sample>,net_histories:HashMap<String,VecDeque<NetSample>>,current_cpu:Option<f64>,cpu_quality:&'static str,current_network:Vec<(String,f64,f64)>}
fn read(p:&str)->String {fs::read_to_string(p).unwrap_or_default()}
// The fixture root is available only in debug builds and only for an
// explicitly loopback-bound QA process. Production always reads kernel paths.
fn telemetry_path(path:&str)->String{
    if cfg!(debug_assertions)&&std::env::var("CUDY_MONITOR_BIND").ok().is_some_and(|v|v.starts_with("127.0.0.1:")){
        if let Ok(root)=std::env::var("CUDY_MONITOR_TELEMETRY_FIXTURE"){
            if root.starts_with('/'){return format!("{root}{path}")}
        }
    }
    path.to_string()
}
fn telemetry_read(path:&str)->String{read(&telemetry_path(path))}

fn platform()->&'static str {
    if std::path::Path::new("/etc/openwrt_release").exists() || read("/etc/os-release").contains("OpenWrt") {"OpenWrt"}
    else if read("/etc/os-release").contains("Keenetic") {"KeeneticOS"}
    else {"Linux / Entware"}
}
fn valid_iface(name:&str)->bool{
    !name.is_empty() && name.len()<=32 &&
    name.bytes().all(|b|b.is_ascii_alphanumeric() || matches!(b,b'-'|b'_'|b'.'|b'@'))
}
// /proc/net/route represents the main IPv4 table. This is NOT a proof of Internet reachability
// or policy-routing correctness. Equal-priority routes across different devices are ambiguous.
fn default_wan_from_routes(source:&str)->(Option<String>,&'static str){
    let mut best:Option<(u64,String)>=None;
    let mut ambiguous=false;
    for line in source.lines().skip(1){
        let fields:Vec<_>=line.split_whitespace().collect();
        if fields.len()<8 {continue;}
        let iface=fields[0];
        if !valid_iface(iface)||iface=="lo" || fields[1]!="00000000" || fields[7]!="00000000" {continue;}
        let flags=match u32::from_str_radix(fields[3],16){Ok(v)=>v,Err(_)=>continue};
        if flags&1==0 || flags&0x200!=0 {continue;} // must be UP; ignore REJECT
        let metric=match fields[6].parse::<u64>(){Ok(v)=>v,Err(_)=>continue};
        match &best{
            None=>{best=Some((metric,iface.into()));ambiguous=false;}
            Some((old,_)) if metric<*old=>{best=Some((metric,iface.into()));ambiguous=false;}
            Some((old,name)) if metric==*old && name!=iface=>ambiguous=true,
            _=>{}
        }
    }
    match best{
        None=>(None,"missing"),
        Some(_) if ambiguous=>(None,"ambiguous"),
        Some((_,iface))=>(Some(iface),"main_ipv4_route")
    }
}
fn default_wan()->(Option<String>,&'static str){
    let source=telemetry_read("/proc/net/route");
    // Unreadable/invalid table is not evidence that a default route is absent.
    let valid=source.lines().next().is_some_and(|line|line.split_whitespace().take(8).eq(["Iface","Destination","Gateway","Flags","RefCnt","Use","Metric","Mask"]));
    if !valid||source.lines().skip(1).filter(|line|!line.trim().is_empty()).any(|line|{
        let fields:Vec<_>=line.split_whitespace().take(8).collect();
        fields.len()<8||!valid_iface(fields[0])||fields[1].len()!=8||fields[2].len()!=8||fields[7].len()!=8||u32::from_str_radix(fields[1],16).is_err()||u32::from_str_radix(fields[2],16).is_err()||u32::from_str_radix(fields[7],16).is_err()||u32::from_str_radix(fields[3],16).is_err()||fields[6].parse::<u64>().is_err()
    }){return (None,"unavailable")}
    default_wan_from_routes(&source)
}
fn num(s:&str)->u64{s.trim().parse().unwrap_or(0)}
fn quoted(s:&str)->String {let mut v=String::from("\"");for c in s.chars(){match c {'"'=>v.push_str("\\\""),'\\'=>v.push_str("\\\\"),'\n'=>v.push_str("\\n"),'\r'=>v.push_str("\\r"),'\t'=>v.push_str("\\t"),c if c.is_control()=>{},c=>v.push(c)}}v.push('"');v}
fn json_number(v:Option<f64>)->String{v.filter(|n|n.is_finite()).map(|n|format!("{n:.2}")).unwrap_or_else(||"null".into())}
fn json_integer(v:Option<u64>)->String{v.map(|n|n.to_string()).unwrap_or_else(||"null".into())}
fn parse_cpu_ticks<'a>(fields:impl Iterator<Item=&'a str>)->Option<Cpu>{
    // guest and guest_nice are already included in user/nice. Do not double-count.
    let values:Vec<u64>=fields.take(8).map(str::parse::<u64>).collect::<Result<_,_>>().ok()?;
    if values.len()<4{return None}
    let total=values.iter().try_fold(0u64,|sum,n|sum.checked_add(*n))?;
    let idle=values[3].checked_add(values.get(4).copied().unwrap_or(0))?;
    Some(Cpu{total,idle})
}
fn cpu_from(source:&str)->(Option<Cpu>,&'static str){
    if source.is_empty(){return (None,"unavailable")}
    let Some(line)=source.lines().find(|line|line.split_whitespace().next()==Some("cpu")) else{return (None,"invalid")};
    let value=parse_cpu_ticks(line.split_whitespace().skip(1));
    let quality=if value.is_some(){"ok"}else{"invalid"};
    (value,quality)
}
fn cpu()->Option<Cpu>{cpu_from(&telemetry_read("/proc/stat")).0}
fn measured_cpu(old:Option<&Cpu>,new:Option<&Cpu>)->(Option<f64>,&'static str){
    let (Some(old),Some(new))=(old,new) else{return (None,"warming")};
    let (Some(dt),Some(di))=(new.total.checked_sub(old.total),new.idle.checked_sub(old.idle)) else{return (None,"invalid")};
    if di>dt{return (None,"invalid")}
    if dt==0{return (None,"warming")}
    (Some(cpu_percent(dt,di)),"ok")
}
fn nets()->HashMap<String,Net>{let mut m=HashMap::new();for l in read("/proc/net/dev").lines().skip(2){if let Some((name,rest))=l.split_once(':'){let a:Vec<_>=rest.split_whitespace().collect();if a.len()>8 && name.trim()!="lo"{m.insert(name.trim().to_string(),Net{rx:num(a[0]),tx:num(a[8])});}}}m}
// A driver restart, link reinitialization or counter rollover can lower RX/TX
// counters. Never connect samples from different counter epochs in the chart.
fn network_rates(previous:Option<&Net>,current:&Net,seconds:f64)->(f64,f64,bool){
    match previous{
        Some(old) if current.rx<old.rx || current.tx<old.tx => (0.0,0.0,true),
        Some(old) => (
            current.rx.saturating_sub(old.rx) as f64/seconds,
            current.tx.saturating_sub(old.tx) as f64/seconds,
            false
        ),
        None => (0.0,0.0,false),
    }
}
fn mem_kib(source:&str,key:&str)->Option<u64>{
    source.lines().find(|line|line.starts_with(key))
        .and_then(|line|line.split_whitespace().nth(1))
        .and_then(|value|value.parse::<u64>().ok())
}
fn htop_used_kib(source:&str)->Option<u64>{
    let total=mem_kib(source,"MemTotal:")?;
    let free=mem_kib(source,"MemFree:")?;
    let buffers=mem_kib(source,"Buffers:")?;
    let cached=mem_kib(source,"Cached:")?;
    let reclaimable=mem_kib(source,"SReclaimable:")?;
    let shared=mem_kib(source,"Shmem:")?;
    Some(total.saturating_sub(free).saturating_sub(buffers)
        .saturating_sub(cached).saturating_sub(reclaimable).saturating_add(shared).min(total))
}
struct MemoryReading {total:Option<u64>,used:Option<u64>,cached:Option<u64>,htop_used:Option<f64>,available:Option<f64>,percent:Option<f64>,quality:&'static str}
fn memory_from(source:&str)->MemoryReading{
    let total=mem_kib(source,"MemTotal:").filter(|n|*n>0);
    let available=mem_kib(source,"MemAvailable:").filter(|n|total.is_some_and(|t|*n<=t));
    let used=total.zip(available).map(|(t,a)|t-a);
    let quality=if source.is_empty(){"unavailable"}else if total.is_none(){"invalid"}
        else if available.is_none(){if source.lines().any(|l|l.starts_with("MemAvailable:")){"invalid"}else{"unavailable"}}else{"ok"};
    MemoryReading{total:total.map(|n|n/1024),used:used.map(|n|n/1024),cached:mem_kib(source,"Cached:").map(|n|n/1024),
        htop_used:total.and_then(|_|htop_used_kib(source)).map(|n|n as f64/1024.0),available:available.map(|n|n as f64/1024.0),
        percent:used.zip(total).map(|(u,t)|100.0*u as f64/t as f64),quality}
}
fn mem_detail()->MemoryReading{memory_from(&telemetry_read("/proc/meminfo"))}
// Disk usage is sampled at most every 10 seconds, with a bounded df child.
#[derive(Clone)]
struct DiskReading {total:Option<u64>,used:Option<u64>,path:&'static str,quality:&'static str,percent:Option<f64>}
fn disk_from(source:&str,path:&'static str)->DiskReading{
    let invalid=|quality|DiskReading{total:None,used:None,path,quality,percent:None};
    let Some(line)=source.lines().last() else{return invalid("unavailable")};
    let a:Vec<_>=line.split_whitespace().collect();
    if a.len()<6{return invalid("invalid")}
    let (Ok(total),Ok(used))=(a[1].parse::<u64>(),a[2].parse::<u64>()) else{return invalid("invalid")};
    if total==0||used>total{return invalid("invalid")}
    DiskReading{total:Some(total/1024),used:Some(used/1024),path,quality:"ok",percent:Some(100.0*used as f64/total as f64)}
}
fn disk()->DiskReading{
    let path=if std::env::var("CUDY_MONITOR_NATIVE_APK").ok().as_deref()==Some("1")||platform()=="OpenWrt"{"/overlay"}else{"/opt"};
    let unavailable=||DiskReading{total:None,used:None,path,quality:"unavailable",percent:None};
    let fixture=telemetry_path("/proc/monitor-df");
    if fixture!="/proc/monitor-df"{return disk_from(&read(&fixture),path)}
    if path=="/opt"&&fs::metadata("/opt/etc").is_err(){return unavailable()}
    let Ok(mut child)=Command::new("df").args(["-Pk",path]).stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn() else{return unavailable()};
    let deadline=Instant::now()+Duration::from_millis(750);
    loop {match child.try_wait(){
        Ok(Some(status))=>{
            if !status.success(){return unavailable()}
            let mut out=String::new();
            if child.stdout.take().and_then(|pipe|pipe.take(8192).read_to_string(&mut out).ok()).is_none(){return unavailable()}
            return disk_from(&out,path)
        }
        Ok(None) if Instant::now()<deadline=>thread::sleep(Duration::from_millis(25)),
        _=>{let _=child.kill();let _=child.wait();return unavailable()}
    }}
}
fn disk_metric_source(path:&str)->&'static str{if path=="/overlay"{"df -Pk /overlay"}else{"df -Pk /opt"}}
fn own_ticks()->(Option<u64>,&'static str){health::self_ticks(&telemetry_read("/proc/self/stat"))}
fn own_rss()->(Option<f64>,&'static str){
    let source=telemetry_read("/proc/self/status");
    let value=mem_kib(&source,"VmRSS:").map(|n|n as f64/1024.0);
    let quality=if value.is_some(){"ok"}else if source.lines().any(|l|l.starts_with("VmRSS:")){"invalid"}else{"unavailable"};
    (value,quality)
}
fn own_binary()->(Option<u64>,&'static str){
    match fs::metadata(telemetry_path("/proc/self/exe")){
        Ok(meta) if meta.is_file()=>(Some(meta.len()),"ok"),
        Ok(_)=>(None,"invalid"),
        Err(_)=>(None,"unavailable")
    }
}
fn valid_millidegrees(v:i64)->bool{(1000..=150000).contains(&v)}
fn rci_radio_temps(body:&[u8])->Vec<(String,f64)>{
 let Ok(value)=serde_json::from_slice::<serde_json::Value>(body) else{return Vec::new()};
 ["WifiMaster0","WifiMaster1"].iter().filter_map(|name|{
  let raw=value.get(*name)?.get("temperature")?;
  let temp=raw.as_f64().or_else(||raw.as_str()?.parse::<f64>().ok())?;
  if !temp.is_finite() || !(1.0..=150.0).contains(&temp){return None}
  Some((format!("rci:{name}"),temp))
 }).collect()
}
fn keenetic_radio_temps()->Vec<(String,f64)>{
 if platform()=="OpenWrt"||std::env::var("CUDY_MONITOR_NATIVE_APK").ok().as_deref()==Some("1"){return Vec::new()}
 // Fixed loopback endpoint, no redirects, proxies, credentials or writes.
 let Ok(o)=Command::new("curl").args(["-q","--noproxy","*","-fsS","--connect-timeout","1","--max-time","3","http://127.0.0.1:79/rci/show/interface"]).output() else{return Vec::new()};
 if !o.status.success() || o.stdout.len()>524288{return Vec::new()}
 rci_radio_temps(&o.stdout)
}
#[cfg(test)]
#[test]
fn keenetic_radio_fixture(){
 assert_eq!(rci_radio_temps(br#"{"WifiMaster0":{"temperature":60},"WifiMaster1":{"temperature":60}}"#),vec![("rci:WifiMaster0".into(),60.0),("rci:WifiMaster1".into(),60.0)]);
 assert_eq!(rci_radio_temps(br#"{"WifiMaster0":{"temperature":"58"},"WifiMaster1":{"temperature":999}}"#),vec![("rci:WifiMaster0".into(),58.0)]);
 assert!(rci_radio_temps(b"invalid").is_empty());
 assert!(rci_radio_temps(br#"{"WifiMaster0":{"temperature":null}}"#).is_empty());
}
fn scan_sysfs_temps(thermal:&str,hwmon:&str)->(Vec<(String,f64)>,usize){
 let mut out=Vec::new();
 let mut rejected=0;
 let mut seen=std::collections::HashSet::new();
 // Canonical files (not equal readings or labels) identify exact aliases.
 // Keep canonical paths internal; display only kernel names and class indices.
 let mut sample=|path:std::path::PathBuf,title:String|{
  let identity=fs::canonicalize(&path).unwrap_or_else(|_|path.clone());
  if seen.contains(&identity){return}
  match fs::read_to_string(&path).ok().and_then(|raw|raw.trim().parse::<i64>().ok()) {
   Some(v) if valid_millidegrees(v)=>{seen.insert(identity);out.push((title,v as f64/1000.));}
   _=>rejected+=1,
  }
 };
 // Thermal zones are preferred when a sysfs file is also exposed by hwmon.
 // Both classes expose millidegrees Celsius on Linux.
 for (root,prefix,kind) in [(thermal,"thermal_zone","thermal"),(hwmon,"hwmon","hwmon")] {
  if let Ok(entries)=fs::read_dir(root) {
   let mut entries:Vec<_>=entries.flatten().filter(|e|{
    let n=e.file_name();let n=n.to_string_lossy();
    n.strip_prefix(prefix).is_some_and(|suffix|!suffix.is_empty()&&suffix.bytes().all(|b|b.is_ascii_digit()))
   }).collect();
   entries.sort_by_key(|e|e.file_name());
   for entry in entries {
    let p=entry.path();
    let id=entry.file_name().to_string_lossy().into_owned();
    if kind=="thermal" {
     let name=fs::read_to_string(p.join("type")).unwrap_or_default();
     let title=if name.trim().is_empty(){format!("thermal:{id}")}else{format!("thermal:{}",name.trim())};
     sample(p.join("temp"),title);
    } else if let Ok(files)=fs::read_dir(&p) {
     let name=fs::read_to_string(p.join("name")).unwrap_or_default();
     let mut files:Vec<_>=files.flatten().collect();
     files.sort_by_key(|e|e.file_name());
     for file in files {
      let fname=file.file_name().to_string_lossy().into_owned();
      let Some(digits)=fname.strip_prefix("temp").and_then(|v|v.strip_suffix("_input")) else{continue};
      if digits.is_empty()||!digits.bytes().all(|b|b.is_ascii_digit()){continue}
      let key=format!("temp{digits}");
      let label=fs::read_to_string(p.join(format!("{key}_label"))).unwrap_or_default();
      let name=if name.trim().is_empty(){id.as_str()}else{name.trim()};
      let label=if label.trim().is_empty(){key.as_str()}else{label.trim()};
      // Class index/channel disambiguates distinct files with the same label.
      let title=format!("hwmon:{name}:{label} [{id}:{key}]");
      sample(file.path(),title);
     }
    }
   }
  }
 }
 (out,rejected)
}
fn scan_temps()->(Vec<(String,f64)>,usize){
 let (mut out,rejected)=scan_sysfs_temps(&telemetry_path("/sys/class/thermal"),&telemetry_path("/sys/class/hwmon"));
 // Preserve distinct source identities; equal readings do not prove duplication.
 let radio=keenetic_radio_temps();
 out.truncate(32usize.saturating_sub(radio.len()));
 out.extend(radio);
 out.truncate(32);(out,rejected)
}
fn temps()->Vec<(String,f64)>{scan_temps().0}
fn temperature_quality(readings:&[(String,f64)],rejected:usize)->&'static str{
 if readings.is_empty(){if rejected>0{"invalid"}else{"unavailable"}}else if rejected>0{"partial"}else{"ok"}
}
fn sample_quality(quality:&'static str,age:u64)->&'static str{if age>6{"stale"}else{quality}}
fn sensor_role(name:&str)->Option<&'static str>{
 let n=name.to_ascii_lowercase();
 // Do not infer Wi-Fi from generic MediaTek SoC names or a numeric hwmon index.
 if ["wifi","wi-fi","wlan","wireless","radio","phy0","phy1"].iter().any(|s|n.contains(s)){return Some("wifi")}
 if ["cpu","soc","processor","package","mt7981","mt7621"].iter().any(|s|n.contains(s)){return Some("cpu")}
 None
}
fn sensor_roles(readings:&[(String,f64)])->(Option<f64>,Option<f64>){
 let mut cpu=None;let mut wifi=None;
 for (name,value) in readings {
  match sensor_role(name) {
   Some("cpu") if cpu.is_none()=>cpu=Some(*value),
   Some("wifi") if wifi.is_none()=>wifi=Some(*value),
   _=>()
  }
 }
 (cpu,wifi)
}
fn procs()->Vec<(String,u64,Option<u64>)>{
    let mut p=Vec::new();
    if let Ok(it)=fs::read_dir("/proc"){for e in it.flatten(){
        let id=e.file_name().to_string_lossy().to_string();let Ok(pid)=id.parse::<u64>() else{continue};
        let n=read(&format!("/proc/{id}/comm"));if n.is_empty(){continue}
        let status=read(&format!("/proc/{id}/status"));
        let kb=mem_kib(&status,"VmRSS:").map(|v|v/1024);
        p.push((n.trim().to_string(),pid,kb));
    }}
    p.sort_by(|a,b|b.2.cmp(&a.2));p.truncate(32);p
}
fn pid_ticks()->HashMap<u64,u64>{
 let mut out=HashMap::new();
 if let Ok(entries)=fs::read_dir("/proc"){for e in entries.flatten(){
  let name=e.file_name().to_string_lossy().to_string();
  if let Ok(pid)=name.parse::<u64>(){
   let stat=read(&format!("/proc/{pid}/stat"));
   if let Some((_,tail))=stat.rsplit_once(')'){
    let values:Vec<_>=tail.split_whitespace().collect();
    if values.len()>12 {if let (Ok(u),Ok(k))=(values[11].parse::<u64>(),values[12].parse::<u64>()){if let Some(total)=u.checked_add(k){out.insert(pid,total);}}}
   }
  }
 }}
 out
}
fn cpu_percent(dt:u64,di:u64)->f64{if dt==0{0.0}else{(100.0*dt.saturating_sub(di) as f64/dt as f64).clamp(0.0,100.0)}}
// Keep the active default-route WAN in bounded network history even on
// firmware exposing dozens of VLANs, Wi-Fi radios and virtual interfaces.
fn select_history_interfaces(mut available:Vec<(String,f64,f64)>,wan:Option<&str>)->Vec<(String,f64,f64)>{
    available.retain(|x|valid_iface(&x.0));
    available.sort_by(|a,b|{
        let rank=|v:&str| if Some(v)==wan{0}
            else if v=="eth2.4"||v=="wan"||v=="pppoe-wan"{1}
            else if v=="br-lan"||v=="br0"{2}
            else if v.starts_with("wlan")||v.starts_with("ra"){3}else{4};
        rank(&a.0).cmp(&rank(&b.0))
            .then_with(||(b.1+b.2).total_cmp(&(a.1+a.2)))
            .then_with(||a.0.cmp(&b.0))
    });
    available.truncate(16);
    available
}
fn sample(state:&Arc<Mutex<State>>){
    let now=Instant::now();
    let (nc,source_quality)=cpu_from(&telemetry_read("/proc/stat"));
    let ticks=core_ticks();
    let pid_now=pid_ticks();
    let nn=nets();
    // Collect filesystem-backed metrics BEFORE taking the state mutex.
    // API handlers also acquire this lock; slow sysfs/proc reads must not
    // stall dashboard responses while the sampler is running.
    let (need_temp,need_disk,device_cache)={
        let s=state.lock().unwrap_or_else(|e|e.into_inner());
        (now.duration_since(s.history_at)>=Duration::from_secs(10),s.alerts.disk_due(now.duration_since(s.boot).as_secs()),s.device_cache.clone())
    };
    // Free idle private observations without ever waiting on the inventory lock.
    if let Ok(mut cache)=device_cache.try_lock(){cache.expire_idle();}
    if let Some(registry)=LOCAL_ACTION_REGISTRY.get(){if let Ok(mut registry)=registry.try_lock(){registry.expire(now);}}
    let memory=mem_detail();
    let own_tick=own_ticks();let own_mem=own_rss();let own_disk=own_binary();
    let new_disk=if need_disk{Some(disk())}else{None};
    let history_readings:Vec<(String,f64)>=if need_temp {temps().into_iter().collect()}else{Vec::new()};
    let history_temp=history_readings.first().map(|(_,v)|*v);
    let (cpu_temp,wifi_temp)=sensor_roles(&history_readings);
    let (route_wan,_)=default_wan();
    let mut s=state.lock().unwrap_or_else(|e|e.into_inner());
    let dt=nc.as_ref().zip(s.cpu.as_ref()).and_then(|(new,old)|new.total.checked_sub(old.total));
    let secs=now.duration_since(s.last).as_secs_f64().max(0.2);
    let (value,quality)=measured_cpu(s.cpu.as_ref(),nc.as_ref());
    s.current_cpu=value;
    s.cpu_quality=if source_quality=="ok"{quality}else{source_quality};
    let system_quality=s.cpu_quality;
    s.own_resources.update(own_tick,dt,system_quality,own_mem,own_disk);
    s.pid_usage=pid_now.iter().filter_map(|(pid,total)|{
        let delta=total.checked_sub(*s.pid_ticks.get(pid)?)?;
        let dt=dt.filter(|v|*v>0)?;
        if s.current_cpu.is_none(){return None}
        Some((*pid,(100.0*delta as f64/dt as f64).min(100.0)))
    }).collect();
    s.pid_ticks=pid_now;
    s.current_cores=ticks.iter().map(|(idx,t)|{
        let old=s.core_ticks.iter().find(|(i,_)|i==idx).map(|(_,old)|old);
        (*idx,measured_cpu(old,Some(t)).0)
    }).collect();
    s.core_ticks=ticks;
    // Detect a new counter epoch for an interface before adding new points.
    // Clear only that interface's old history: unrelated WAN/LAN traces remain.
    let mut reset_ifaces=Vec::new();
    s.current_network=nn.iter().map(|(name,v)|{
        let (rx,tx,reset)=network_rates(s.nets.get(name),v,secs);
        if reset{reset_ifaces.push(name.clone());}
        (name.clone(),rx,tx)
    }).collect();
    for name in reset_ifaces{
        s.net_histories.remove(&name);
    }
    if now.duration_since(s.history_at)>=Duration::from_secs(10) {
        // Reuse metrics collected outside the mutex; no USB writes.
        let ram=memory.percent;
        let point=Sample{sec:now.duration_since(s.boot).as_secs(),cpu:s.current_cpu,ram,temp:history_temp,cpu_temp,wifi_temp};
        if s.history.len()==HISTORY_POINTS{s.history.pop_front();}
        s.history.push_back(point);
        s.history_at=now;
    }
    // One slot per confirmed resource incident; no assumed DNS/WAN/log failure.
    let event_sec=now.duration_since(s.boot).as_secs();
    let disk_observation=new_disk.as_ref().map(|d|(d.percent,d.quality,disk_metric_source(d.path)));
    if let Some(disk)=new_disk{s.disk_reading=disk;s.disk_at=now;}
    let current_cpu=(s.current_cpu,s.cpu_quality);
    let transitions=s.alerts.observe(event_sec,current_cpu,(memory.percent,memory.quality),disk_observation);
    let messages=[
        ("Высокая нагрузка CPU","Нагрузка CPU восстановилась"),
        ("Высокое использование RAM","Использование RAM восстановилось"),
        ("Мало места на накопителе","Использование накопителя восстановилось")
    ];
    for (i,transition) in transitions.iter().enumerate(){
        if let Some(t)=transition{
            if s.events.len()>=80{s.events.pop_front();}
            s.events.push_back((event_sec,if *t=="active"{messages[i].0}else{messages[i].1}.to_string()));
        }
    }
    // Auto-discover OpenWrt/Keenetic network devices with bounded RAM use.
    let tracked=select_history_interfaces(s.current_network.clone(),route_wan.as_deref());
    let allowed:std::collections::HashSet<_>=tracked.iter().map(|x|x.0.clone()).collect();
    s.net_histories.retain(|k,_|allowed.contains(k));
    let traffic_sec=now.duration_since(s.boot).as_secs();
    for (name,rx,tx) in tracked{
        let list=s.net_histories.entry(name).or_insert_with(||VecDeque::with_capacity(NETWORK_POINTS));
        if list.len()==NETWORK_POINTS{list.pop_front();}
        list.push_back(NetSample{sec:traffic_sec,rx,tx});
    }
    // HashMap iteration order changes between polls; keep interface order stable.
    s.current_network.sort_by(|a,b|a.0.cmp(&b.0));
    s.cpu=nc;s.nets=nn;s.last=now;
}
fn history_json(state:&Arc<Mutex<State>>)->String {
    let points={let s=state.lock().unwrap_or_else(|e|e.into_inner());s.history.iter().cloned().collect::<Vec<_>>()};
    let mut out=String::with_capacity(points.len()*56+40);
    out.push_str("{\"interval_sec\":10,\"max_points\":1080,\"points\":[");
    for (i,p) in points.iter().enumerate(){
        if i>0 {out.push(',');}
        let t=p.temp.map(|t|format!("{t:.1}")).unwrap_or_else(||"null".into());
        let cpu_t=p.cpu_temp.map(|t|format!("{t:.1}")).unwrap_or_else(||"null".into());
        let wifi_t=p.wifi_temp.map(|t|format!("{t:.1}")).unwrap_or_else(||"null".into());
        out.push_str(&format!("[{},{},{},{},{},{}]",p.sec,json_number(p.cpu),json_number(p.ram),t,cpu_t,wifi_t));
    }
    out.push_str("]}");
    out
}
fn network_history_json(state:&Arc<Mutex<State>>,iface:&str)->String{
    let points={let s=state.lock().unwrap_or_else(|e|e.into_inner());s.net_histories.get(iface).map(|x|x.iter().cloned().collect::<Vec<_>>()).unwrap_or_default()};
    let mut out=format!("{{\"interface\":{},\"interval_sec\":2,\"max_points\":150,\"points\":[",quoted(iface));
    for (i,p) in points.iter().enumerate(){
        if i>0{out.push(',');}
        out.push_str(&format!("[{},{:.0},{:.0}]",p.sec,p.rx,p.tx));
    }
    out.push_str("]}");out
}
fn core_ticks()->Vec<(usize,Cpu)>{
    let text=telemetry_read("/proc/stat");let mut out=Vec::new();
    for line in text.lines(){
        let mut it=line.split_whitespace();let key=it.next().unwrap_or("");
        if let Some(index)=key.strip_prefix("cpu").and_then(|x|x.parse::<usize>().ok()){
            if let Some(value)=parse_cpu_ticks(it){out.push((index,value));}
        }
    }
    out.truncate(16);out
}
fn cpu_clock_mhz()->Option<u64>{
 for path in ["/sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq","/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_cur_freq"]{
  let khz=num(&read(path));if khz>0{return Some(khz/1000);}
 }
 None
}
fn connections()->(Option<u64>,Option<u64>){
    (telemetry_read("/proc/sys/net/netfilter/nf_conntrack_count").trim().parse().ok(),telemetry_read("/proc/sys/net/netfilter/nf_conntrack_max").trim().parse::<u64>().ok().filter(|n|*n>0))
}
fn logs_json(state:&Arc<Mutex<State>>)->String{
    let events={let s=state.lock().unwrap_or_else(|e|e.into_inner());s.events.iter().cloned().collect::<Vec<_>>()};
    let mut out=String::from("{\"source\":\"monitor\",\"max_events\":80,\"events\":[");
    for (i,(sec,msg)) in events.iter().rev().enumerate(){
        if i>0{out.push(',');}
        out.push_str(&format!("[{},{}]",sec,quoted(msg)));
    }
    out.push_str("]}");out
}

// Diagnostics are read-only and bounded. This is intentionally a conservative,
// best-effort redactor: users must inspect exported text before sharing it.
fn diagnostic_token(token:&str)->String{
    let t=token.trim_matches(|c:char|!c.is_ascii_alphanumeric() && c!='.' && c!=':' && c!='@');
    let lower=t.to_ascii_lowercase();
    let sensitive_key=["password","passwd","token","secret","cookie","authorization","apikey","api_key","private","credential","ssid","psk","bearer"];
    if sensitive_key.iter().any(|x|lower.contains(x)) {return "[скрыто]".into();}
    // IP and MAC addresses are useful for the owner's local diagnostics.
    // Keep credential/email/URL masking, including overlong non-address values.
    let address_like=t.parse::<std::net::IpAddr>().is_ok()
        || t.split(':').next().unwrap_or("").parse::<std::net::Ipv4Addr>().is_ok()
        || {
            let octets:Vec<_>=t.split(':').collect();
            octets.len()==6 && octets.iter().all(|x|
                x.len()==2 && x.bytes().all(|c|c.is_ascii_hexdigit()))
        };
    if lower.contains("://") || t.contains('@') || (t.len()>36 && !address_like){
        return "[скрыто]".into();
    }
    token.chars().filter(|c|!c.is_control()).take(160).collect()
}
fn sanitize_diag(line:&str)->String{
    // Discard lines with obvious credentials rather than risk partial disclosure.
    let low=line.to_ascii_lowercase();
    if ["password","passwd","token=","secret","authorization","api_key","cookie=","private key","psk=","ssid=","bearer "].iter().any(|v|low.contains(v)){
        return "[строка со служебными данными скрыта]".into();
    }
    line.split_whitespace().take(28).map(diagnostic_token).collect::<Vec<_>>().join(" ").chars().take(240).collect()
}
// KeeneticOS `ndmc` prints terminal control sequences and sometimes wraps one
// logical log event over several physical lines. Do not show those fragments as
// separate records. This parser only accepts fixed read-only ndmc output.
fn strip_console_escapes(input:&str)->String{
    let mut out=String::with_capacity(input.len());
    let mut chars=input.chars().peekable();
    while let Some(c)=chars.next(){
        if c=='\x1b' {
            if chars.peek()==Some(&'[') {
                chars.next();
                // Consume terminal CSI parameters until its final byte.
                for code in chars.by_ref() {
                    if ('@'..='~').contains(&code){break;}
                }
            } else {
                // Bare ESC control commands have a single following character.
                chars.next();
            }
        } else if c=='\r' {
            // CR updates the current terminal line; treat it as a newline.
            out.push('\n');
        } else if !c.is_control() || c=='\n' || c=='\t' {
            out.push(c);
        }
    }
    out
}
fn keenetic_log_starts_event(line:&str)->bool {
    let s=line.trim_start().as_bytes();
    s.len()>4 && matches!(s[0],b'I'|b'E'|b'W'|b'D'|b'N'|b'C'|b'F')
        && s[1]==b' ' && s[2]==b'['
}
fn keenetic_log_events(output:&str)->Vec<String>{
    let clean=strip_console_escapes(output);
    let mut entries=Vec::new();
    let mut current=String::new();
    for raw in clean.lines(){
        let line=raw.trim();
        if line.is_empty(){continue;}
        if keenetic_log_starts_event(line){
            if !current.is_empty(){entries.push(std::mem::take(&mut current));}
            current.push_str(line);
        } else if !current.is_empty() {
            // Append a wrapped continuation only to an already detected event.
            // Cap work and output even with a malformed or enormous CLI response.
            if current.len()<512 {
                current.push(' ');
                current.push_str(line.chars().take(512-current.len()).collect::<String>().as_str());
            }
        }
    }
    if !current.is_empty(){entries.push(current);}
    entries
}
// A read-only ndmc log request can itself open and close a CLI session.
// Keep these messages available via "show service events", but do not let
// repetitive CLI housekeeping crowd out useful recent events by default.
fn is_ndmc_session_housekeeping(event:&str)->bool{
    let x=event.to_ascii_lowercase();
    x.contains("ndm: core::session: client disconnected.")
        || (x.contains("ndm: core::server: started session")
            && x.contains("/var/run/ndm.core.socket"))
}
fn log_entries(source:&str,include_cli_sessions:bool)->(String,Vec<(u64,String)>,bool){
    let mut lines=Vec::new();
    let mut available=true;
    match source{
        "system"=>{
            // KeeneticOS has a separate system journal from Entware syslog.
            // Prefer this fixed read-only CLI command on Entware even if
            // logread succeeds with an empty unrelated local buffer.
            let native=std::env::var("CUDY_MONITOR_NATIVE_APK").ok().as_deref()==Some("1");
            let keenetic=if native{None}else{
                Command::new("ndmc").args(["-c","show log once"]).output().ok()
                    .filter(|out|out.status.success()&&!out.stdout.is_empty())
                    .map(|out|keenetic_log_events(&String::from_utf8_lossy(&out.stdout)))
                    .filter(|events|!events.is_empty())
            };
            // OpenWrt supports -l; other Linux variants may not.
            // No shell and no user-controlled arguments are ever executed.
            if let Some(events)=keenetic {
                for event in events.iter().rev()
                    .filter(|e|include_cli_sessions || !is_ndmc_session_housekeeping(e))
                    .take(80) {
                    lines.push((0,sanitize_diag(event)));
                }
            } else {
                let limited=Command::new("logread").args(["-l","100"]).output();
                let output=match limited {
                    Ok(out) if out.status.success()=>Some(out),
                    _=>Command::new("logread").output().ok().filter(|out|out.status.success()),
                };
                if let Some(out)=output {
                    let text=String::from_utf8_lossy(&out.stdout);
                    for line in text.lines().rev().take(80){
                        if !line.trim().is_empty(){lines.push((0,sanitize_diag(line)));}
                    }
                }else{
                    available=false;
                }
            }
        }
        "updates"=>{
            // Detached native updater writes this volatile file. Never disclose raw logs.
            if std::env::var("CUDY_MONITOR_NATIVE_APK").ok().as_deref()==Some("1"){
                let data=fs::read("/tmp/cudy-monitor-update.log").unwrap_or_default();
                let cut=data.len().saturating_sub(16_384);
                let text=String::from_utf8_lossy(&data[cut..]);
                for line in text.lines().rev().take(80){
                    lines.push((0,sanitize_diag(line)));
                }
            }else{
                available=false; // OpenWrt-only update journal is unavailable on Entware.
            }
        }
        _=>{}
    }
    (source.to_string(),lines,available)
}
fn diagnostics_json(source:&str,include_cli_sessions:bool)->String{
    let (source,events,available)=log_entries(source,include_cli_sessions);
    let mut out=format!("{{\"source\":{},\"max_events\":80,\"redacted\":true,\"available\":{available},\"events\":[",quoted(&source));
    for (i,(ts,msg)) in events.iter().enumerate(){
        if i>0{out.push(',');}
        out.push_str(&format!("[{},{}]",ts,quoted(msg)));
    }
    out.push_str("]}");out
}
// Linux /proc/<pid>/stat starttime is field 22 in USER_HZ clock ticks.
// Read only metrics for known services, never process arguments or secrets.
fn service_pid_age(stat:&str,boot_uptime:f64)->Option<u64>{
    let (_,tail)=stat.rsplit_once(')')?;
    let fields:Vec<_>=tail.split_whitespace().collect();
    let ticks=fields.get(19)?.parse::<u64>().ok()?;
    if !boot_uptime.is_finite() || boot_uptime<0.0{return None}
    let start=ticks as f64/100.0; // Linux USER_HZ on supported ARM64 kernels
    if start>boot_uptime{return None}
    Some((boot_uptime-start).floor() as u64)
}
fn service_metrics(pids:&[u32],pid_load:&HashMap<u64,f64>,boot_uptime:f64)->(Option<f64>,Option<f64>,Option<u64>){
    if pids.is_empty(){return(Some(0.0),Some(0.0),None)}
    let mut rss_kb=Some(0u64);
    let mut cpu=Some(0.0);
    let mut oldest=None;let mut age_complete=true;
    if pids.len()>32{return (None,None,None)}
    for pid in pids {
        let status=read(&format!("/proc/{pid}/status"));
        rss_kb=rss_kb.zip(mem_kib(&status,"VmRSS:")).and_then(|(a,b)|a.checked_add(b));
        cpu=cpu.zip(pid_load.get(&(*pid as u64)).copied()).map(|(a,b)|a+b);
        if let Some(age)=service_pid_age(&read(&format!("/proc/{pid}/stat")),boot_uptime){
            oldest=Some(oldest.map_or(age,|old:u64|old.max(age)));
        }else{age_complete=false;}
    }
    (rss_kb.map(|n|n as f64/1024.0),cpu.map(|n:f64|n.min(100.0)),if age_complete{oldest}else{None})
}
fn service_restarted(before:&[u32],after:&[u32])->bool{
    !after.is_empty() && (before.is_empty() ||
        (before.iter().all(|old|!after.contains(old)) &&
         after.iter().any(|new|!before.contains(new))))
}
fn service_action_json(state:&Arc<Mutex<State>>)->String{
    let a={state.lock().unwrap_or_else(|e|e.into_inner()).service_action.clone()};
    match a {
        None=>"{\"action\":null}".to_string(),
        Some(v)=>format!("{{\"action\":{{\"id\":{},\"name\":{},\"verb\":{},\"state\":{},\"detail\":{}}}}}",
            v.id,quoted(&v.name),quoted(&v.verb),quoted(&v.state),quoted(&v.detail))
    }
}
// ---- Service discovery -------------------------------------------------
// The panel never invents a service list: it enumerates the platform's own
// init scripts. Keenetic Ported/Entware uses /opt/etc/init.d (rc.unslung starts
// every executable S* script), native OpenWrt uses /etc/init.d (procd, enabled
// through /etc/rc.d/S* links). Only names, state and bounded metrics are read:
// no command arguments, no environment, no secrets.
const SERVICE_LIMIT:usize=64;
#[derive(Clone)]
struct ServiceInfo{
    id:String,name:String,desc:String,category:&'static str,manager:&'static str,
    script:String,running:bool,enabled:bool,enabled_known:bool,daemon:bool,status_known:bool,protected:bool,pids:Vec<u32>
}
fn service_manager()->&'static str{
    if std::env::var("CUDY_MONITOR_NATIVE_APK").ok().as_deref()==Some("1")||platform()=="OpenWrt"{"openwrt"}
    else if std::path::Path::new("/opt/etc/init.d").is_dir()||platform()=="KeeneticOS"{"entware"}
    else{"none"}
}
// The directory can be redirected only by an absolute path that exists, which
// keeps the panel usable in tests without weakening production discovery.
fn service_dir(manager:&str)->Option<String>{
    if let Ok(custom)=std::env::var("CUDY_MONITOR_SERVICE_DIR"){
        if custom.starts_with('/'){return Some(custom)}
    }
    match manager{"entware"=>Some("/opt/etc/init.d".into()),"openwrt"=>Some("/etc/init.d".into()),_=>None}
}
// S99cudy-monitor -> cudy-monitor, S00kmod_config -> kmod_config, K10foo -> foo.
fn service_slug(file_name:&str)->String{
    let prefix=file_name.as_bytes();
    let base=if matches!(prefix.first(),Some(b'S'|b'K'))&&prefix.get(1).map(|c|c.is_ascii_digit()).unwrap_or(false){
        file_name[1..].trim_start_matches(|c:char|c.is_ascii_digit()).trim_start_matches(|c|c=='-'||c=='_')
    }else{file_name};
    if base.is_empty(){file_name.to_lowercase()}else{base.to_lowercase()}
}
// Read one shell assignment from the init script header without executing it.
fn service_field(text:&str,key:&str)->Option<String>{
    for raw in text.lines().take(400){
        let line=raw.trim();
        if line.is_empty()||line.starts_with('#'){continue}
        let Some(rest)=line.strip_prefix(key) else{continue};
        let Some(value)=rest.trim_start().strip_prefix('=') else{continue};
        let value=value.trim().trim_matches('"').trim_matches('\'').trim();
        if !value.is_empty(){return Some(value.to_string())}
    }
    None
}
// Multi-process suites that do not declare PROCS in their init script.
// d2k runs four daemons (d2kd, d2kc, d2ktg, d2kpanel); shell helpers are
// short-lived and are deliberately not counted.
fn service_process_aliases(slug:&str)->&'static [&'static str]{
    match slug{
        "d2k"=>&["d2kd","d2kc","d2ktg","d2kpanel"],"dropbear"=>&["dropbear"],
        "doqd"|"doq"=>&["doqd"],"doq-web"=>&["doq-web"],
        "cudy-monitor"|"cudy-monitor-pro"=>&["cudy-monitor-pro"],
        "dnsmasq"=>&["dnsmasq"],"odhcpd"=>&["odhcpd"],"network"=>&["netifd"],
        _=>&[],
    }
}
fn process_candidates(procs:Option<String>,slug:&str)->Vec<String>{
    let mut out=Vec::new();
    if let Some(list)=procs{
        for item in list.split_whitespace(){
            if !item.is_empty(){out.push(item.to_string())}
        }
    }
    for alias in service_process_aliases(slug){
        let alias=alias.to_string();
        if !out.contains(&alias){out.push(alias)}
    }
    for extra in [slug.to_string(),format!("{slug}d")]{
        if !out.contains(&extra){out.push(extra)}
    }
    out
}
// Read the process inventory once per discovery, rather than rescanning /proc
// once for each service. Exact comm or argv[0] basename only; never compare a
// truncated prefix or expose command arguments. A disappearing PID is normal.
struct ServiceProcesses { items:Vec<(u32,String,String)>, complete:bool }
fn service_processes_in(root:&str)->ServiceProcesses{
    let mut snapshot=ServiceProcesses{items:Vec::new(),complete:true};
    let Ok(entries)=fs::read_dir(root) else{snapshot.complete=false;return snapshot};
    for entry in entries{
        let Ok(entry)=entry else{snapshot.complete=false;continue};
        let id=entry.file_name().to_string_lossy().to_string();
        let Ok(pid)=id.parse::<u32>() else{continue};
        let path=entry.path();
        let comm=fs::read_to_string(path.join("comm")).ok().map(|s|s.trim().to_string());
        // Bound the read and prefer the basename of the first field only.
        let command=fs::File::open(path.join("cmdline")).ok().and_then(|f|{
            let mut first=Vec::new();
            f.take(4096).read_to_end(&mut first).ok()?;
            if first.is_empty(){return Some(String::new())}
            let end=first.iter().position(|b|*b==0)?;
            let first=std::str::from_utf8(&first[..end]).ok()?;
            Some(first.rsplit('/').next().unwrap_or("").to_string())
        });
        // A live inaccessible entry means that negative process evidence is
        // incomplete. Exited entries are an expected race and not an error.
        if (comm.is_none()||command.is_none())&&path.exists(){snapshot.complete=false;}
        snapshot.items.push((pid,comm.unwrap_or_default(),command.unwrap_or_default()));
    }
    snapshot
}
fn pids_for_candidates_in(candidates:&[String],snapshot:&ServiceProcesses)->Vec<u32>{
    let mut pids:Vec<u32>=snapshot.items.iter().filter(|(_,comm,base)|{
        candidates.iter().any(|name|name==base||(!comm.is_empty()&&comm.len()<15&&name==comm))
    }).map(|(pid,_,_)|*pid).collect();
    pids.sort_unstable();pids.dedup();pids
}
fn service_category(slug:&str,desc:&str)->&'static str{
    let text=format!("{} {}",slug.to_lowercase(),desc.to_lowercase());
    if text.contains("cudy-monitor"){return "system"}
    if text.contains("dropbear")||text.contains("ssh"){return "network"}
    if text.contains("d2k")||text.contains("doq")||text.contains("keenkit"){return "d2k_doq"}
    if text.contains("wi-fi")||text.contains("wifi")||text.contains("wlan")||text.contains("hostapd"){return "wifi"}
    if text.contains("firewall")||text.contains("iptables")||text.contains("ipset")||text.contains("vpn"){return "security"}
    if text.contains("lighttpd")||text.contains("nginx")||text.contains("httpd"){return "extra"}
    if text.contains("dns")||text.contains("network")||text.contains("lan")||text.contains("wan"){return "network"}
    "extra"
}
// Services the panel must never stop by itself: itself, SSH access, the DNS
// resolver. Bulk actions skip them and report what was skipped.
fn service_protected(slug:&str)->bool{matches!(slug,"cudy-monitor"|"cudy-monitor-pro"|"dropbear"|"doqd"|"doq"|"doq-web"|"network"|"dnsmasq"|"odhcpd"|"firewall")}
struct ServiceDiscovery { manager:&'static str, scan_status:&'static str, services:Vec<ServiceInfo> }
fn openwrt_enabled_in(dir:&str)->Option<Vec<String>>{
    let mut enabled=Vec::new();
    for entry in fs::read_dir(dir).ok()?{
        let entry=entry.ok()?;
        let name=entry.file_name().to_string_lossy().to_string();
        if name.starts_with('S')&&name.as_bytes().get(1).map(|c|c.is_ascii_digit()).unwrap_or(false){
            if entry.path().exists(){enabled.push(name[1..].trim_start_matches(|c:char|c.is_ascii_digit()).to_string());}
        }
    }
    Some(enabled)
}
fn valid_service_script_name(name:&str,manager:&str)->bool{
    if name.is_empty()||name.len()>80||!name.bytes().all(|c|c.is_ascii_alphanumeric()||matches!(c,b'-'|b'_')){return false}
    match manager{
        "entware"=>name.starts_with('S')&&name.as_bytes().get(1).map(|c|c.is_ascii_digit()).unwrap_or(false)&&service_slug(name)!=name.to_lowercase(),
        "openwrt"=>true,
        _=>false,
    }
}
fn service_display_name(slug:&str,procs:&Option<String>)->String{
    match slug{
        "d2k"=>"D2K".into(),"doq"|"doqd"=>"DoQ".into(),"doq-web"=>"DoQ Panel".into(),
        "keenkit"=>"KeenKit".into(),"cudy-monitor"|"cudy-monitor-pro"=>"Monitor Pro".into(),
        _=>procs.as_deref().and_then(|s|s.split_whitespace().next()).unwrap_or(slug).to_string(),
    }
}
fn service_state(s:&ServiceInfo)->&'static str{
    if s.running{"running"}
    else if !s.status_known{"unknown"}
    else if !s.daemon{"oneshot"}
    // Autostart describes configuration, not that a failed start occurred.
    else{"stopped"}
}
fn service_can_confirm(s:&ServiceInfo)->bool{s.status_known&&s.daemon}
fn discover_services_from(dir:&str,manager:&'static str,proc_root:&str,rc_dir:&str)->ServiceDiscovery{
    let mut result=ServiceDiscovery{manager,scan_status:"complete",services:Vec::new()};
    if !matches!(manager,"entware"|"openwrt"){result.scan_status="unsupported";return result}
    let Ok(entries)=fs::read_dir(dir) else{result.scan_status="unavailable";return result};
    let mut names=Vec::new();
    for entry in entries{
        let Ok(entry)=entry else{result.scan_status="partial";continue};
        let Some(name)=entry.file_name().to_str().map(str::to_string) else{result.scan_status="partial";continue};
        if valid_service_script_name(&name,manager){names.push(name)}
    }
    names.sort();
    if names.len()>SERVICE_LIMIT{result.scan_status="partial";}
    let processes=service_processes_in(proc_root);
    let enabled_units=if manager=="openwrt"{openwrt_enabled_in(rc_dir)}else{None};
    for name in names.into_iter().take(SERVICE_LIMIT){
        let path=format!("{dir}/{name}");
        let Ok(meta)=fs::metadata(&path) else{result.scan_status="partial";continue};
        if !meta.is_file(){continue}
        let executable=meta.permissions().mode()&0o111!=0;
        let text=fs::read_to_string(&path).ok();
        if text.is_none(){result.scan_status="partial";}
        let text=text.as_deref().unwrap_or("");
        // Native OpenWrt's init dir uses unprefixed rc.common scripts, not
        // Entware's Snn names. Exclude helper files, backups and foreign scripts.
        if manager=="openwrt"&&!text.is_empty()&&!text.lines().next().unwrap_or("").contains("/etc/rc.common"){continue}
        let slug=if manager=="openwrt"{name.clone()}else{service_slug(&name)};
        if result.services.iter().any(|s|s.id==slug){result.scan_status="partial";continue}
        let procs=service_field(text,"PROCS").or_else(||service_field(text,"PROC")).filter(|v|v.split_whitespace().all(|n|!n.is_empty()&&n.bytes().all(|c|c.is_ascii_alphanumeric()||matches!(c,b'-'|b'_'|b'.'))));
        let mut desc=service_field(text,"DESC").unwrap_or_else(||slug.clone());
        if let Some(list)=procs.as_ref(){
            desc=desc.replace("$PROCS",list).replace("$PROC",list);
        }
        let (enabled,enabled_known)=match manager{
            "openwrt"=>enabled_units.as_ref().map(|ids|(ids.contains(&slug),true)).unwrap_or((false,false)),
            _=>(service_field(text,"ENABLED").map(|v|v.eq_ignore_ascii_case("yes")).unwrap_or(true)&&executable,!text.is_empty()),
        };
        // PROCS and the built-in adapter aliases are explicit process evidence.
        // A script without metadata is not necessarily a daemon or a oneshot.
        let known_oneshot=manager=="entware"&&slug=="kmod_config";
        let daemon=procs.is_some()||!service_process_aliases(&slug).is_empty();
        let candidates=if daemon{process_candidates(procs.clone(),&slug)}else{Vec::new()};
        let pids=pids_for_candidates_in(&candidates,&processes);
        let status_known=!pids.is_empty()||known_oneshot||(daemon&&processes.complete&&!text.is_empty());
        let category=service_category(&slug,&desc);
        result.services.push(ServiceInfo{
            id:slug.clone(),name:service_display_name(&slug,&procs),desc,category,manager,script:path,
            running:!pids.is_empty(),enabled,enabled_known,daemon,status_known,
            protected:service_protected(&slug),pids
        });
    }
    result
}
#[cfg(test)]
fn discover_services_in(dir:&str,manager:&'static str)->Vec<ServiceInfo>{
    discover_services_from(dir,manager,"/proc","/etc/rc.d").services
}
fn discover_service_snapshot()->ServiceDiscovery{
    let manager=service_manager();
    match service_dir(manager){
        Some(dir)=>discover_services_from(&dir,manager,"/proc","/etc/rc.d"),
        None=>ServiceDiscovery{manager,scan_status:"unsupported",services:Vec::new()},
    }
}
fn discover_services()->Vec<ServiceInfo>{discover_service_snapshot().services}
fn service_rows_json(services:&[ServiceInfo],pid_load:&HashMap<u64,f64>,boot_uptime:f64)->String{
    let mut out=String::from("[");
    for (i,s) in services.iter().enumerate(){
        if i>0{out.push(',')}
        let state=service_state(s);
        let (rss,cpu,age)=service_metrics(&s.pids,pid_load,boot_uptime);
        let metrics_known=s.status_known&&s.daemon;
        let rss_json=json_number(if metrics_known{rss}else{None});
        let cpu_json=json_number(if metrics_known{cpu}else{None});
        let pid=s.pids.first().map(|p|p.to_string()).unwrap_or_else(||"null".into());
        let age_json=age.map(|a|a.to_string()).unwrap_or_else(||"null".into());
        let enabled_json=if s.enabled_known{s.enabled.to_string()}else{"null".into()};
        let count_json=if s.status_known{s.pids.len().to_string()}else{"null".into()};
        out.push_str(&format!(
            "{{\"id\":{},\"name\":{},\"desc\":{},\"category\":{},\"manager\":{},\"installed\":true,\"detected\":{},\"running\":{},\"state\":{},\"enabled\":{},\"protected\":{},\"daemon\":{},\"pid\":{},\"processes\":{},\"ram_mb\":{},\"cpu_pct\":{},\"uptime_sec\":{age_json}}}",
            quoted(&s.id),quoted(&s.name),quoted(&s.desc),quoted(s.category),quoted(s.manager),
            s.running,s.running,quoted(state),enabled_json,s.protected,s.daemon,pid,count_json,rss_json,cpu_json));
    }
    out.push(']');out
}
fn services_json(pid_load:&HashMap<u64,f64>,boot_uptime:f64,access:lan_access::Access)->String{
    let snapshot=discover_service_snapshot();
    format!("{{\"schema_version\":1,\"manager\":{},\"scan_status\":{},\"service_actions_enabled\":{},\"services\":{}}}",
        quoted(snapshot.manager),quoted(snapshot.scan_status),service_actions_enabled_for(access)&&snapshot.scan_status=="complete",service_rows_json(&snapshot.services,pid_load,boot_uptime))
}
// One fail-closed policy is shared by individual and bulk mutations. Network,
// DNS (including DoQ), SSH and the monitor stay read-only regardless of opt-in.
fn service_action_allowed(id:&str,verb:&str)->bool{
    matches!(verb,"start"|"stop"|"restart"|"enable"|"disable")&&!service_protected(id)
}
fn pids_for_service(id:&str)->Option<Vec<u32>>{
    let snapshot=discover_service_snapshot();
    if snapshot.scan_status!="complete"{return None}
    snapshot.services.into_iter().find(|s|s.id==id&&service_can_confirm(s)).map(|s|s.pids)
}
fn record_event(s:&Arc<Mutex<State>>,detail:String){
    let mut st=s.lock().unwrap_or_else(|e|e.into_inner());
    let elapsed=st.boot.elapsed().as_secs();
    if st.events.len()>=80{st.events.pop_front();}
    st.events.push_back((elapsed,detail));
}
// Autostart uses the platform's own mechanism: procd enable/disable on native
// OpenWrt, the executable bit on Entware because rc.unslung starts only
// executable S* scripts. Vendor script contents are never edited.
fn service_set_autostart(service:&ServiceInfo,enable:bool)->Result<(),String>{
    if service.manager=="openwrt"{
        let script=&service.script;
        let mut child=Command::new(script).arg(if enable{"enable"}else{"disable"})
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null()).spawn().map_err(|e|e.to_string())?;
        let deadline=Instant::now()+Duration::from_secs(10);
        loop {
            match child.try_wait(){
                Ok(Some(status))=>return if status.success(){Ok(())}else{Err("init script rejected the change".into())},
                Ok(None) if Instant::now()<deadline=>thread::sleep(Duration::from_millis(100)),
                Ok(None)=>{let _=child.kill();let _=child.wait();return Err("init script timed out".into())},
                Err(err)=>{let _=child.kill();let _=child.wait();return Err(err.to_string())},
            }
        }
    }
    let meta=fs::metadata(&service.script).map_err(|e|e.to_string())?;
    let mut mode=meta.permissions().mode();
    if enable{mode|=0o111}else{mode&=!0o111}
    fs::set_permissions(&service.script,fs::Permissions::from_mode(mode)).map_err(|e|e.to_string())
}
// Log files can be megabytes long and may contain bytes that are not valid
// UTF-8, so only the tail is read and invalid sequences are replaced instead
// of silently producing an empty answer.
fn read_tail(path:&str,max_bytes:usize)->String{
    use std::io::{Seek,SeekFrom};
    let Ok(mut file)=fs::File::open(path) else{return String::new()};
    let len=file.metadata().map(|meta|meta.len()).unwrap_or(0);
    let start=len.saturating_sub(max_bytes as u64);
    if file.seek(SeekFrom::Start(start)).is_err(){return String::new()}
    let mut buffer=Vec::new();
    {
        use std::io::Read;
        let _=file.take(max_bytes as u64).read_to_end(&mut buffer);
    }
    let text=String::from_utf8_lossy(&buffer).to_string();
    if start==0{return text}
    match text.split_once('\n'){
        Some((_,rest))=>rest.to_string(),
        None=>String::new(),
    }
}
fn log_file_lines(path:&str,limit:usize)->Vec<String>{
    tail_lines(&read_tail(path,262_144),limit).iter().map(|line|sanitize_diag(line)).collect()
}
fn service_logs_json(service:&ServiceInfo,limit:usize)->String{
    let mut source=String::new();
    let mut lines:Vec<String>=Vec::new();
    // 1. A service may write its own file next to the platform log directory.
    for path in [format!("/opt/var/log/{}.log",service.id),
                 format!("/opt/var/log/{}.log",service.name),
                 format!("/var/log/{}.log",service.id)]{
        if std::path::Path::new(&path).is_file(){
            let found=log_file_lines(&path,limit);
            if !found.is_empty(){source=path;lines=found;break}
        }
    }
    // 2. Some services keep a log directory of their own (for example /opt/d2k/log).
    if source.is_empty(){
        if let Some(path)=newest_log_file(&format!("/opt/{}/log",service.id)){
            let found=log_file_lines(&path,limit);
            if !found.is_empty(){source=path;lines=found}
        }
    }
    // 3. Native OpenWrt keeps everything in logread.
    if source.is_empty() && service.manager=="openwrt"{
        if let Ok(out)=Command::new("logread").arg("-e").arg(&service.id).output(){
            let text=String::from_utf8_lossy(&out.stdout).to_string();
            if !text.trim().is_empty(){
                source="logread".into();
                lines=tail_lines(&text,limit).iter().map(|line|sanitize_diag(line)).collect();
            }
        }
    }
    // 4. Entware services log through syslog: filter the system journal by name.
    if source.is_empty() && lines.is_empty(){
        let (_,events,available)=log_entries("system",false);
        if available {
            let needles=vec![service.id.to_lowercase(),service.name.to_lowercase()];
            let matched:Vec<String>=events.iter()
                .filter(|(_,line)|log_matches(line,&needles))
                .map(|(_,line)|line.clone()).collect();
            source="system".into();
            lines=tail_lines(&matched.join("\n"),limit).iter().map(|line|line.to_string()).collect();
        }
    }
    let state=if source.is_empty(){"unavailable"}else if lines.is_empty(){"empty"}else{"ok"};
    let mut o=format!("{{\"service\":{},\"state\":{},\"source\":{},\"lines\":[",
        quoted(&service.id),quoted(state),quoted(&source));
    for (i,line) in lines.iter().enumerate(){
        if i>0{o.push(',')}
        o.push_str(&quoted(line));
    }
    o.push_str("]}");
    o
}
fn tail_lines(text:&str,limit:usize)->Vec<&str>{
    let mut lines:Vec<&str>=text.lines().filter(|line|!line.trim().is_empty()).collect();
    if lines.len()>limit{lines=lines.split_off(lines.len()-limit)}
    lines
}
fn newest_log_file(dir:&str)->Option<String>{
    let entries=fs::read_dir(dir).ok()?;
    let mut best:Option<(std::time::SystemTime,String)>=None;
    for entry in entries.flatten(){
        let path=entry.path();
        if !path.is_file(){continue}
        let Some(modified)=entry.metadata().ok().and_then(|meta|meta.modified().ok()) else{continue};
        let name=path.to_string_lossy().to_string();
        if best.as_ref().map(|(time,_)|modified>*time).unwrap_or(true){best=Some((modified,name))}
    }
    best.map(|(_,name)|name)
}
// Syslog lines rarely carry the unit name, so match the unit id or the process
// name the init script declares. Hyphenated ids also match their spaced form
// ("doq-web" appears in the journal as "doq web service").
fn log_matches(line:&str,needles:&[String])->bool{
    let low=line.to_lowercase();
    needles.iter().any(|needle|{
        if needle.len()<=2{return false}
        if low.contains(needle){return true}
        let spaced=needle.replace('-'," ");
        spaced!=*needle&&low.contains(&spaced)
    })
}
// Bulk actions never touch protected units or one-shot scripts, and the caller
// must confirm the exact displayed service IDs against fresh discovery,
// so a same-count replacement cannot alter the confirmed target set.
fn bulk_targets(services:&[ServiceInfo],verb:&str)->(Vec<ServiceInfo>,Vec<String>){
    let mut affected=Vec::new();
    let mut skipped=Vec::new();
    for service in services{
        let skip=service.protected||!service_can_confirm(service)||!service_action_allowed(&service.id,verb)
            ||(verb=="start"&&service.running)
            ||(verb!="start"&&!service.running);
        if skip{skipped.push(service.id.clone())}else{affected.push(service.clone())}
        if affected.len()>=20{break}
    }
    (affected,skipped)
}
fn run_service_script(script:&str,verb:&str,limit:Duration)->Result<(),String>{
    let mut child=Command::new(script).arg(verb)
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null()).spawn().map_err(|e|e.to_string())?;
    let deadline=Instant::now()+limit;
    loop {
        match child.try_wait(){
            Ok(Some(status))=>return if status.success(){Ok(())}else{Err("script exited with an error".into())},
            Ok(None) if Instant::now()<deadline=>thread::sleep(Duration::from_millis(150)),
            Ok(None)=>{let _=child.kill();let _=child.wait();return Err("script timed out".into())},
            Err(err)=>{let _=child.kill();let _=child.wait();return Err(err.to_string())},
        }
    }
}
// ---- Packages and third-party services ---------------------------------
// Read-only inventory. The panel never installs anything from this code path:
// it reports what the platform package manager knows and what a third-party
// service says about itself, so an update is a conscious decision.
fn run_capture(program:&str,args:&[&str],limit:Duration)->Option<String>{
    let mut child=Command::new(program).args(args)
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null()).spawn().ok()?;
    let mut stdout=child.stdout.take();
    let reader=thread::spawn(move||{
        let mut buffer=String::new();
        if let Some(stream)=stdout.as_mut(){
            use std::io::Read;
            let _=stream.read_to_string(&mut buffer);
        }
        buffer
    });
    let deadline=Instant::now()+limit;
    loop {
        match child.try_wait(){
            Ok(Some(_))=>break,
            Ok(None) if Instant::now()<deadline=>thread::sleep(Duration::from_millis(80)),
            _=>{let _=child.kill();let _=child.wait();break}
        }
    }
    let text=reader.join().unwrap_or_default();
    if text.trim().is_empty(){None}else{Some(text)}
}
fn valid_package_name(name:&str)->bool{
    !name.is_empty()&&name.len()<=64&&
        name.chars().all(|c|c.is_ascii_alphanumeric()||matches!(c,'.'|'_'|'+'|'-'))
}
// `name - version` for installed packages and `name - installed - candidate`
// for upgradable ones.
fn parse_package_line(line:&str)->Option<(String,String,String)>{
    let parts:Vec<&str>=line.split(" - ").map(|part|part.trim()).collect();
    if !matches!(parts.len(),2|3){return None}
    if !valid_package_name(parts[0]){return None}
    let installed=parts[1];
    if installed.is_empty()||installed.len()>64{return None}
    let candidate=if parts.len()==3{parts[2].to_string()}else{String::new()};
    Some((parts[0].to_string(),installed.to_string(),candidate))
}
fn package_inventory()->(Vec<(String,String)>,Vec<(String,String)>){
    let installed=run_capture("opkg",&["list-installed"],Duration::from_secs(8))
        .map(|text|text.lines().filter_map(parse_package_line)
            .map(|(name,version,_)|(name,version)).take(300).collect())
        .unwrap_or_default();
    let upgradable=run_capture("opkg",&["list-upgradable"],Duration::from_secs(8))
        .map(|text|text.lines().filter_map(parse_package_line)
            .map(|(name,_,candidate)|(name,candidate)).filter(|(_,c)|!c.is_empty()).take(300).collect())
        .unwrap_or_default();
    (installed,upgradable)
}
// D2K publishes a signed release state file next to its own updater.
fn d2k_app_json(state:&str)->Option<String>{
    let value:serde_json::Value=serde_json::from_str(state).ok()?;
    let text=|key:&str|value.get(key).and_then(|v|v.as_str()).unwrap_or("").to_string();
    let latest=value.get("latest").and_then(|v|v.get("release_id"))
        .and_then(|v|v.as_str()).unwrap_or("").to_string();
    let current=text("current");
    if current.is_empty()&&latest.is_empty(){return None}
    let auto=value.get("auto").and_then(|v|v.as_bool()).unwrap_or(false);
    let check_ok=value.get("check_ok").and_then(|v|v.as_bool()).unwrap_or(false);
    let checked=value.get("checked_utc").and_then(|v|v.as_u64()).unwrap_or(0);
    let up_to_date=!current.is_empty()&&current==latest;
    Some(format!("{{\"id\":\"d2k\",\"name\":\"D2K\",\"kind\":\"github\",\"current\":{},\"latest\":{},\"up_to_date\":{},\"auto_update\":{},\"check_ok\":{},\"checked_utc\":{},\"update_supported\":true}}",
        quoted(&current),quoted(&latest),up_to_date,auto,check_ok,checked))
}
fn packages_json()->String{
    let manager=service_manager();
    let (installed,upgradable)=if manager=="entware"{package_inventory()}else{(Vec::new(),Vec::new())};
    let mut apps:Vec<String>=Vec::new();
    if let Some(app)=d2k_app_json(&read("/opt/d2k/state/update.json")){apps.push(app)}
    // DoQ ships plain binaries without a version string, so the panel says so
    // instead of inventing a version.
    for (id,name,path) in [("doqd","DoQ","/opt/sbin/doqd"),("doq-web","DoQ Panel","/opt/sbin/doq-web")]{
        if std::path::Path::new(path).is_file(){
            apps.push(format!("{{\"id\":{},\"name\":{},\"kind\":\"binary\",\"current\":null,\"latest\":null,\"up_to_date\":null,\"auto_update\":false,\"check_ok\":null,\"checked_utc\":0,\"update_supported\":false}}",
                quoted(id),quoted(name)));
        }
    }
    let mut o=format!("{{\"schema_version\":1,\"manager\":{},\"actions_enabled\":{},\"packages\":[",
        quoted(manager),package_actions_enabled());
    for (i,(name,version)) in installed.iter().enumerate(){
        if i>0{o.push(',')}
        let candidate=upgradable.iter().find(|(pkg,_)|pkg==name).map(|(_,v)|v.clone()).unwrap_or_default();
        o.push_str(&format!("{{\"name\":{},\"version\":{},\"candidate\":{}}}",
            quoted(name),quoted(version),quoted(&candidate)));
    }
    o.push_str("],\"apps\":[");
    o.push_str(&apps.join(","));
    o.push_str("]}");
    o
}
fn admin_flag(name:&str,file:&str)->bool{
    // The operator must explicitly opt in; absence, bad values and I/O errors deny.
    if std::env::var("CUDY_MONITOR_QA_READONLY").ok().as_deref()==Some("1"){return false}
    match std::env::var(name){
        Ok(value)=>return value.trim()=="1",
        Err(std::env::VarError::NotUnicode(_))=>return false,
        Err(std::env::VarError::NotPresent)=>{}
    }
    let config=if std::env::var("CUDY_MONITOR_NATIVE_APK").ok().as_deref()==Some("1"){
        "/etc/cudy-monitor-pro"
    }else{"/opt/etc/cudy-monitor"};
    fs::read_to_string(format!("{config}/{file}")).map(|v|v.trim()=="1").unwrap_or(false)
}
fn package_actions_enabled()->bool{false} // No package mutation executor exists yet.
fn service_actions_enabled()->bool{
    matches!(auth_state(),AuthState::Enabled(_)) && admin_flag("CUDY_MONITOR_SERVICE_ACTIONS","service-actions")
}
fn update_actions_enabled()->bool{
    matches!(auth_state(),AuthState::Enabled(_)) && admin_flag("CUDY_MONITOR_UPDATE_ACTIONS","update-actions")
}
fn qa_readonly()->bool{std::env::var("CUDY_MONITOR_QA_READONLY").ok().as_deref()==Some("1")}
fn service_actions_enabled_for(access:lan_access::Access)->bool{
    !qa_readonly()&&(access.local()||service_actions_enabled())
}
fn update_actions_enabled_for(access:lan_access::Access)->bool{
    !qa_readonly()&&(access.local()||update_actions_enabled())&&signed_update::ready().is_some()
}
fn data(s:&Arc<Mutex<State>>,access:lan_access::Access)->String{
    let (cpu,mut cpu_quality,sample_age,sample_sec,network,core_load,pid_load,own,alerts,diagnostics,disk,disk_age,now_sec)={
        let state=s.lock().unwrap_or_else(|e|e.into_inner());
        (state.current_cpu,state.cpu_quality,state.last.elapsed().as_secs(),state.last.duration_since(state.boot).as_secs(),
         state.current_network.clone(),state.current_cores.clone(),state.pid_usage.clone(),state.own_resources.clone(),state.alerts.clone(),state.diagnostics.clone(),
         state.disk_reading.clone(),state.disk_at.elapsed().as_secs(),state.boot.elapsed().as_secs())
    };
    cpu_quality=sample_quality(cpu_quality,sample_age);
    let fresh=sample_age<=6;
    let memory=mem_detail();
    let disk_fresh=disk_age<=25&&fresh;
    let (dt,du,dm,disk_quality)=(if disk_fresh{disk.total}else{None},if disk_fresh{disk.used}else{None},disk.path,if disk_fresh{disk.quality}else{"stale"});
    let own_json=own.json(sample_age);
    let (wan_iface,wan_route_status)=default_wan();
    let alerts_json=diagnostics.enrich(alerts.json(now_sec,sample_age),now_sec,wan_route_status);
    let wan_json=wan_iface.as_deref().map(quoted).unwrap_or_else(||"null".into());
    let (connections,connections_max)=connections();
    let cpu_mhz=cpu_clock_mhz();
    let service_actions=service_actions_enabled_for(access);
    let up=telemetry_read("/proc/uptime").split_whitespace().next().and_then(|x|x.parse::<f64>().ok()).filter(|v|v.is_finite()&&*v>=0.0);
    let (readings,rejected)=scan_temps();
    let (cpu_temp,wifi_temp)=sensor_roles(&readings);
    let temp_quality=temperature_quality(&readings,rejected);
    let identity=identity::snapshot(&telemetry_path(""),std::env::var("CUDY_MONITOR_NATIVE_APK").ok().as_deref()==Some("1"));
    let mut o=format!("{{\"model\":{},\"platform\":{},\"identity\":{},\"cpu\":{},\"mem_total\":{},\"mem_used\":{},\"mem_cached\":{},\"mem_htop_used\":{},\"mem_available\":{},\"mem_pct\":{},\"disk_total\":{},\"disk_used\":{},\"disk_pct\":{},\"disk_mount\":{},\"uptime\":{},\"wan_iface\":{},\"wan_route_status\":{},\"cpu_temp\":{},\"wifi_temp\":{},\"telemetry\":{{\"sample_sec\":{},\"sample_age_sec\":{},\"cpu\":{},\"memory\":{},\"disk\":{},\"temperature\":{}}},\"temps\":[",
        quoted(identity.model()),quoted(identity.platform()),identity.json(),json_number(if fresh{cpu}else{None}),
        json_integer(memory.total),json_integer(memory.used),json_integer(memory.cached),json_number(memory.htop_used),json_number(memory.available),json_number(memory.percent),
        json_integer(dt),json_integer(du),json_number(if disk_fresh{disk.percent}else{None}),quoted(dm),json_integer(up.map(|v|v as u64)),wan_json,quoted(wan_route_status),
        json_number(cpu_temp),json_number(wifi_temp),sample_sec,sample_age,quoted(cpu_quality),quoted(memory.quality),quoted(disk_quality),quoted(temp_quality));
    for (i,(n,c)) in readings.iter().enumerate(){if i>0{o.push(',')}o.push_str(&format!("{{\"name\":{},\"c\":{c:.1}}}",quoted(n)))}
    o.push_str("],\"network\":[");
    for(i,(n,rx,tx))in network.iter().filter(|_|fresh).enumerate(){if i>0{o.push(',')}o.push_str(&format!("{{\"name\":{},\"rx\":{rx:.0},\"tx\":{tx:.0}}}",quoted(n)))}
    o.push_str("],\"cores\":[");
    for(i,(idx,percent))in core_load.iter().enumerate(){if i>0{o.push(',')}o.push_str(&format!("{{\"id\":{},\"usage\":{}}}",idx,json_number(if fresh{*percent}else{None})))}
    o.push_str("],\"processes\":[");
    for(i,(n,pid,rss))in procs().iter().enumerate(){if i>0{o.push(',')}o.push_str(&format!("{{\"name\":{},\"pid\":{pid},\"mem\":{},\"cpu\":{}}}",quoted(n),json_integer(*rss),json_number(if fresh{pid_load.get(pid).copied()}else{None})))}
    let pid_load=if fresh{pid_load}else{HashMap::new()};
    let snapshot=discover_service_snapshot();let services=service_rows_json(&snapshot.services,&pid_load,up.unwrap_or(f64::NAN));
    o.push_str(&format!("],\"services\":{},\"services_manager\":{},\"services_scan_status\":{}",services,quoted(snapshot.manager),quoted(snapshot.scan_status)));
    o.push_str(&format!(",\"connections\":{},\"connections_max\":{},\"cpu_mhz\":{},\"service_actions_enabled\":{},\"update_mode\":{},\"auth_enabled\":{},\"update_actions_enabled\":{},\"monitor_rss_mb\":{},\"monitor_resources\":{},\"alerts\":{},\"device_inventory_access\":{},\"device_inventory_access_mode\":{},\"access_mode\":{},\"local_controls_available\":{},\"local_nonce_required\":{},\"version\":{}}}",json_integer(connections),json_integer(connections_max),json_integer(cpu_mhz),service_actions&&snapshot.scan_status=="complete",quoted(if std::env::var("CUDY_MONITOR_NATIVE_APK").ok().as_deref()==Some("1"){"native_apk"}else{"entware"}),!matches!(auth_state(),AuthState::Disabled),update_actions_enabled_for(access),own_json["rss_mb"],own_json,alerts_json,quoted(if access.devices(){"available"}else{"requires_auth"}),quoted(if access.devices(){access.label()}else{"denied"}),quoted(access.label()),access.local()&&!qa_readonly(),access.local()&&!qa_readonly(),quoted(env!("CARGO_PKG_VERSION"))));o
}
fn respond(s:&mut TcpStream,status:&str,typ:&str,body:&[u8]){let header=format!("HTTP/1.1 {status}\r\nContent-Type: {typ}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nConnection: close\r\n\r\n",body.len());let _=s.write_all(header.as_bytes());let _=s.write_all(body);}
fn constant_time_match(a:&[u8],b:&[u8])->bool{let mut diff=a.len()^b.len();for i in 0..a.len().max(b.len()){diff|=usize::from(a.get(i).copied().unwrap_or(0)^b.get(i).copied().unwrap_or(0));}diff==0}
fn auth_path()->String{
    if cfg!(debug_assertions){if let Ok(path)=std::env::var("CUDY_MONITOR_AUTH_FILE"){return path;}}
    if std::env::var("CUDY_MONITOR_NATIVE_APK").ok().as_deref()==Some("1"){
        "/etc/cudy-monitor-pro/access-token".into()
    }else{"/opt/etc/cudy-monitor/access-token".into()}
}
#[derive(PartialEq,Eq)]
enum AuthState { Disabled, Enabled(String), Invalid }
// A separately stored marker distinguishes never-enabled from a lost key. It is
// retained on failed setup/recovery and removed only by authenticated disable.
fn auth_marker(path:&str)->String{format!("{path}.enabled")}
fn auth_state_at(path:&str)->AuthState{
    let marker=match fs::symlink_metadata(auth_marker(path)){
        Ok(meta) if meta.is_file()=>true,
        Ok(_)=>return AuthState::Invalid,
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>false,
        Err(_)=>return AuthState::Invalid,
    };
    let meta=match fs::symlink_metadata(path){
        Ok(meta)=>meta,
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return if marker{AuthState::Invalid}else{AuthState::Disabled},
        Err(_)=>return AuthState::Invalid,
    };
    // Do not open a symlink, directory or device/FIFO as a credential file.
    // Read at most 67 bytes; malformed/oversize/invalid UTF-8 is never disabled.
    if !meta.is_file() || meta.len()>66 || meta.permissions().mode()&0o077!=0 || meta.permissions().mode()&0o400==0{return AuthState::Invalid}
    let mut value=String::new();
    if fs::File::open(path).and_then(|f|f.take(67).read_to_string(&mut value)).is_err(){return AuthState::Invalid}
    let token=value.trim();
    if value.len()<=66 && token.len()==64 && token.bytes().all(|c|c.is_ascii_hexdigit()){
        AuthState::Enabled(token.to_owned())
    }else{AuthState::Invalid}
}
static AUTH_STATE_LOCK:Mutex<bool>=Mutex::new(false);
// Serialize web mutations through completion/dispatch so auth disable cannot
// interleave with another initial authorization decision. Read-only calls never wait.
static AUTH_MUTATION_LOCK:Mutex<()>=Mutex::new(());
fn auth_state()->AuthState{
    if std::env::var("CUDY_MONITOR_QA_READONLY").ok().as_deref()==Some("1"){return AuthState::Disabled}
    let mut was_enabled=AUTH_STATE_LOCK.lock().unwrap_or_else(|e|e.into_inner());
    let current=auth_state_at(&auth_path());
    if !matches!(current,AuthState::Disabled){*was_enabled=true;}
    // Also lock if both files vanish while the daemon is running (e.g. lost /opt).
    if *was_enabled && matches!(current,AuthState::Disabled){AuthState::Invalid}else{current}
}
fn ensure_auth_marker(path:&str)->std::io::Result<()> {
    let marker=auth_marker(path);
    match fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&marker){
        Ok(mut file)=>{file.write_all(b"1\n")?;file.sync_all()?;},
        Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists && fs::symlink_metadata(&marker).map(|m|m.is_file()).unwrap_or(false)=>{},
        Err(e)=>return Err(e),
    }
    // Persist directory entries before creating/removing the key on flash.
    if let Some(parent)=std::path::Path::new(path).parent(){fs::File::open(parent)?.sync_all()?;}
    Ok(())
}
fn create_auth_token_at(path:&str)->std::io::Result<String>{
    if let Some(parent)=std::path::Path::new(path).parent(){
        fs::create_dir_all(parent)?;
        if parent==std::path::Path::new("/etc/cudy-monitor-pro") || parent==std::path::Path::new("/opt/etc/cudy-monitor") {
            fs::set_permissions(parent,fs::Permissions::from_mode(0o700))?;
        }
    }
    // Marker first: an interrupted creation leaves authentication locked, never open.
    ensure_auth_marker(path)?;
    let mut raw=[0u8;32];
    fs::File::open("/dev/urandom")?.read_exact(&mut raw)?;
    let value=raw.iter().map(|b|format!("{b:02x}")).collect::<String>();
    let mut file=fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    file.write_all(value.as_bytes())?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    if let Some(parent)=std::path::Path::new(path).parent(){fs::File::open(parent)?.sync_all()?;}
    Ok(value)
}
fn disable_auth_at(path:&str)->std::io::Result<()> {
    // Never delete a legacy key before a durable marker exists.
    ensure_auth_marker(path)?;
    fs::remove_file(path)?;
    if let Some(parent)=std::path::Path::new(path).parent(){fs::File::open(parent)?.sync_all()?;}
    fs::remove_file(auth_marker(path))?;
    if let Some(parent)=std::path::Path::new(path).parent(){fs::File::open(parent)?.sync_all()?;}
    Ok(())
}
// Unique header values avoid ambiguous duplicate security headers.
fn unique_header<'a>(req:&'a str,key:&str)->Option<&'a str>{
    let mut values=req.lines().skip(1).take_while(|line|!line.is_empty()).filter_map(|line|line.split_once(':'))
        .filter(|(k,_)|k.eq_ignore_ascii_case(key)).map(|(_,v)|v.trim());
    let value=values.next().unwrap_or("");
    if values.next().is_some(){None}else{Some(value)}
}
fn same_origin(req:&str,c:&TcpStream,action:&str)->bool{
    if !c.local_addr().ok().is_some_and(|local|lan_access::strict_headers(req,local)){return false}
    let (Some(host),Some(origin),Some(page_origin),Some(fetch_site),Some(action_header))=(
        unique_header(req,"Host"),unique_header(req,"Origin"),unique_header(req,"X-Monitor-Page-Origin"),
        unique_header(req,"Sec-Fetch-Site"),unique_header(req,"X-Monitor-Action"))else{return false};
    let expected=format!("http://{host}");
    // Privacy-conscious first-party clients may omit Origin. Their custom,
    // non-simple page-origin header cannot be set cross-site without CORS.
    let origin_ok=if !origin.is_empty(){origin==expected}else{page_origin==expected};
    let host_ok=host==addr_for_host(c)||c.local_addr().ok().is_some_and(|a|a.port()==80&&host==a.ip().to_string());
    !host.is_empty() && host_ok && origin_ok &&
        (page_origin.is_empty() || page_origin==expected) && !matches!(fetch_site,"cross-site"|"same-site") && action_header==action
}
fn authorized(req:&str,token:&str)->bool{
    unique_header(req,"X-Monitor-Token").map(|candidate|constant_time_match(candidate.as_bytes(),token.as_bytes())).unwrap_or(false)
}
fn addr_for_host(c:&TcpStream)->String { c.local_addr().map(|a|a.to_string()).unwrap_or_default() }
// Collect HTTP headers across TCP reads: a single read is not guaranteed to
// contain the entire request line and headers. Never process partial headers.
fn read_headers(c:&mut TcpStream)->std::io::Result<Option<String>> {
    const MAX_HEADERS:usize=8192;
    let mut buf=Vec::with_capacity(1024);
    let mut chunk=[0u8;1024];
    loop {
        let n=c.read(&mut chunk)?;
        if n==0 {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(end)=buf.windows(4).position(|w|w==b"\r\n\r\n") {
            if end+4>MAX_HEADERS { return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,"request headers too large")); }
            // Do not interpret a partial/invalid header as an authenticated request.
            let request=&buf[..end+4];
            if request.contains(&0) { return Ok(None); }
            return Ok(String::from_utf8(request.to_vec()).ok());
        }
        if buf.len()>=MAX_HEADERS { return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,"request headers too large")); }
    }
}
#[cfg(test)]
fn update_available(latest:&str,current:&str)->Option<bool> {
    Some(signed_update::version(latest)? > signed_update::version(current)?)
}
fn device_cache(s:&Arc<Mutex<State>>)->Arc<Mutex<devices::DeviceCache>>{
    s.lock().unwrap_or_else(|e|e.into_inner()).device_cache.clone()
}
fn clear_device_cache(s:&Arc<Mutex<State>>){
    device_cache(s).lock().unwrap_or_else(|e|e.into_inner()).clear();
}
fn socket_lan_proof(request:&str,c:&TcpStream)->Option<lan_access::DirectLan>{
    lan_access::verify_socket(request,c.local_addr().ok()?,c.peer_addr().ok()?)
}
static LOCAL_ACTION_REGISTRY:std::sync::OnceLock<Mutex<local_actions::Registry>>=std::sync::OnceLock::new();
fn local_registry()->&'static Mutex<local_actions::Registry>{LOCAL_ACTION_REGISTRY.get_or_init(||Mutex::new(local_actions::Registry::new()))}
fn clear_local_sessions(){if let Some(registry)=LOCAL_ACTION_REGISTRY.get(){registry.lock().unwrap_or_else(|e|e.into_inner()).clear();}}
fn burn_local_confirmation(request:&str){
    if let (Some(registry),Some(session),Some(nonce))=(LOCAL_ACTION_REGISTRY.get(),unique_header(request,"X-Monitor-Local-Session"),unique_header(request,"X-Monitor-Local-Nonce")){
        registry.lock().unwrap_or_else(|e|e.into_inner()).burn(session,nonce,Instant::now());
    }
}
fn current_auth_context(prior:&AuthState,request:&str)->bool{
    match (prior,auth_state()){
        (AuthState::Disabled,AuthState::Disabled)=>true,
        (AuthState::Enabled(old),AuthState::Enabled(new))=>constant_time_match(old.as_bytes(),new.as_bytes())&&authorized(request,&new),
        _=>false,
    }
}
fn local_key(auth:&AuthState)->Option<&str>{if let AuthState::Enabled(key)=auth{Some(key)}else{None}}
fn script_binding(path:&str)->Option<String>{
    use std::os::unix::fs::MetadataExt;
    let m=fs::metadata(path).ok()?;if !m.is_file(){return None}
    Some(serde_json::json!([path,m.dev(),m.ino(),m.len(),m.mtime(),m.mtime_nsec(),m.mode()]).to_string())
}
fn single_binding(service:&ServiceInfo)->Option<String>{
    Some(serde_json::json!([service.id,script_binding(&service.script)?,service.running,service.enabled,service.enabled_known]).to_string())
}
fn bulk_binding(services:&[ServiceInfo])->Option<String>{
    let mut bindings=services.iter().map(|s|single_binding(s)).collect::<Option<Vec<_>>>()?;
    bindings.sort();Some(serde_json::json!(bindings).to_string())
}
fn affected_ids_match(services:&[ServiceInfo],expected:&[String])->bool{
    let mut ids=services.iter().map(|s|s.id.as_str()).collect::<Vec<_>>();ids.sort_unstable();
    !ids.is_empty()&&ids.windows(2).all(|p|p[0]<p[1])&&ids.iter().copied().eq(expected.iter().map(String::as_str))
}
fn update_binding(version:&str)->Option<(signed_update::Snapshot,String)>{
    let snapshot=signed_update::snapshot()?;let (latest,current)=signed_update::check(&snapshot)?;
    if !signed_update::matches_target(&latest,&current,env!("CARGO_PKG_VERSION"),version){return None}
    let binding=serde_json::json!([version,env!("CARGO_PKG_VERSION"),snapshot.binding()]).to_string();Some((snapshot,binding))
}
fn rollback_binding(expected_current:&str,expected_previous:&str)->Option<(signed_update::Snapshot,String)>{
    let snapshot=signed_update::snapshot()?;let (previous,current)=signed_update::rollback_check(&snapshot)?;
    if !signed_update::matches_rollback(&previous,&current,env!("CARGO_PKG_VERSION"),expected_current,expected_previous){return None}
    let binding=serde_json::json!(["rollback",expected_current,expected_previous,env!("CARGO_PKG_VERSION"),snapshot.binding()]).to_string();Some((snapshot,binding))
}
fn prepare_local_binding(target:&local_actions::Target,auth:&AuthState)->Option<String>{
    match target{
        local_actions::Target::AuthEnable if matches!(auth,AuthState::Disabled)=>Some("auth-disabled".into()),
        local_actions::Target::AuthDisable if matches!(auth,AuthState::Enabled(_))=>Some("auth-enabled".into()),
        local_actions::Target::UpdateApply{version}=>update_binding(version).map(|(_,binding)|binding),
        local_actions::Target::UpdateRollback{current,previous}=>rollback_binding(current,previous).map(|(_,binding)|binding),
        local_actions::Target::Service{id,verb}=>{
            let snapshot=discover_service_snapshot();if snapshot.scan_status!="complete"{return None}
            let service=snapshot.services.iter().find(|s|s.id==*id)?;
            if !service_action_allowed(&service.id,verb)||!service_can_confirm(service)||((verb=="enable"||verb=="disable")&&!service.enabled_known){return None}
            single_binding(service)
        }
        local_actions::Target::Bulk{verb,ids}=>{
            let snapshot=discover_service_snapshot();if snapshot.scan_status!="complete"{return None}
            let (affected,_)=bulk_targets(&snapshot.services,verb);
            if !affected_ids_match(&affected,ids){return None}bulk_binding(&affected)
        }
        _=>None,
    }
}
fn binding_matches(expected:Option<&str>,actual:Option<String>)->bool{
    expected.map_or(true,|value|actual.as_deref()==Some(value))
}
fn local_action_still_allowed(expected:Option<&str>,proof:Option<&lan_access::DirectLan>,auth:&AuthState,request:&str,c:&TcpStream)->bool{
    expected.is_none()||(current_auth_context(auth,request)&&lan_access::proof_unchanged(proof,socket_lan_proof(request,c).as_ref()))
}
fn request_access(request:&str,c:&TcpStream,auth:&AuthState)->(lan_access::Access,Option<lan_access::DirectLan>){
    match auth{
        AuthState::Enabled(key) if authorized(request,key)=>{
            let proof=socket_lan_proof(request,c);
            (if proof.is_some(){lan_access::Access::AuthenticatedLan}else{lan_access::Access::Authenticated},proof)
        }
        AuthState::Disabled=>{
            let (Ok(local),Ok(peer))=(c.local_addr(),c.peer_addr())else{return (lan_access::Access::Denied,None)};
            if lan_access::local_maintenance(request,local,peer){(lan_access::Access::LocalMaintenance,None)}
            else if let Some(proof)=lan_access::verify_socket(request,local,peer){(lan_access::Access::VerifiedLan,Some(proof))}
            else{(lan_access::Access::Denied,None)}
        }
        _=>(lan_access::Access::Denied,None),
    }
}
fn device_access(request:&str,c:&TcpStream)->Result<(lan_access::Access,Option<lan_access::DirectLan>),(&'static str,&'static [u8])>{
    let auth=auth_state();
    match auth{
        AuthState::Invalid=>Err(("503 Service Unavailable",br#"{"error":"authorization configuration unavailable; contact local administrator"}"#)),
        AuthState::Enabled(ref key) if !authorized(request,key)=>Err(("401 Unauthorized",br#"{"error":"unauthorized"}"#)),
        _=>{let access=request_access(request,c,&auth);if access.0.devices(){Ok(access)}else{Err(("403 Forbidden",br#"{"error":"device inventory requires verified direct LAN or enabled authorization","reason":"lan_unverified"}"#))}}
    }
}
fn handle(mut c:TcpStream,s:Arc<Mutex<State>>){
    // LAN clients can view without a token; remote/WAN clients are always denied.
    let peer_ok=c.peer_addr().map(|p|p.ip().is_loopback() || match p.ip(){std::net::IpAddr::V4(v)=>v.is_private(),std::net::IpAddr::V6(_)=>false}).unwrap_or(false);
    if !peer_ok {respond(&mut c,"403 Forbidden","text/plain",b"LAN only");return;}
    let _=c.set_read_timeout(Some(Duration::from_secs(3)));
    let _=c.set_write_timeout(Some(Duration::from_secs(5)));
    let request=match read_headers(&mut c) {
        Ok(Some(request))=>request,
        Ok(None)=>{respond(&mut c,"400 Bad Request","text/plain",b"Malformed request");return;},
        Err(e) if e.kind()==std::io::ErrorKind::InvalidData=>{
            respond(&mut c,"431 Request Header Fields Too Large","text/plain",b"Headers too large");return;
        }
        Err(_)=>return,
    };
    let line=request.lines().next().unwrap_or("");
    // QA listener must never mutate installed configuration or invoke service/OTA helpers.
    if std::env::var("CUDY_MONITOR_QA_READONLY").ok().as_deref()==Some("1") && (!line.starts_with("GET ") || line.starts_with("GET /api/update/")) {
        respond(&mut c,"403 Forbidden","application/json",br#"{"error":"read-only QA instance"}"#);return;
    }
    if line.starts_with("GET / HTTP/") || line.starts_with("GET /index.html HTTP/") {
        respond(&mut c,"200 OK","text/html; charset=utf-8",PAGE.as_bytes());return;
    }
    if line.starts_with("GET /health HTTP/") {
        respond(&mut c,"200 OK","text/plain",b"ok");return;
    }
    let _mutation_guard=if !line.starts_with("GET "){Some(AUTH_MUTATION_LOCK.lock().unwrap_or_else(|e|e.into_inner()))}else{None};
    let auth=auth_state();
    if line.starts_with("GET /api/auth/status HTTP/"){
        let body=match auth{
            AuthState::Disabled=>br#"{"enabled":false,"state":"disabled","bootstrap":"local_admin"}"#.as_slice(),
            AuthState::Enabled(_)=>br#"{"enabled":true,"state":"enabled"}"#.as_slice(),
            AuthState::Invalid=>br#"{"enabled":true,"state":"invalid","error":"authorization configuration unavailable"}"#.as_slice(),
        };
        respond(&mut c,"200 OK","application/json",body);return;
    }
    // Only health, static shell and narrowly scoped auth status stay public.
    // A bad or missing enabled key is never treated as anonymous access.
    match &auth{
        AuthState::Invalid=>{clear_local_sessions();clear_device_cache(&s);respond(&mut c,"503 Service Unavailable","application/json",br#"{"error":"authorization configuration unavailable; contact local administrator"}"#);return;},
        AuthState::Enabled(key) if !authorized(&request,key)=>{burn_local_confirmation(&request);respond(&mut c,"401 Unauthorized","application/json",br#"{"error":"unauthorized"}"#);return;},
        _=>{}
    }
    let (access,access_proof)=request_access(&request,&c,&auth);
    if access==lan_access::Access::Denied{burn_local_confirmation(&request);clear_device_cache(&s);respond(&mut c,"403 Forbidden","application/json",br#"{"error":"verified direct LAN or enabled authorization required","reason":"lan_unverified"}"#);return;}
    if access==lan_access::Access::LocalMaintenance&&line.starts_with("GET /api/status HTTP/"){clear_device_cache(&s);}
    // Local control sessions are automatic protocol state, not an operator opt-in.
    // The existing QA-readonly gate runs before this code.
    if line.starts_with("GET /api/local/session HTTP/"){
        if !access.local()||qa_readonly()||unique_header(&request,"X-Monitor-Local-Client")!=Some("1")||!current_auth_context(&auth,&request){
            respond(&mut c,"403 Forbidden","application/json",br#"{"error":"verified same-origin LAN session required"}"#);return;
        }
        let Some(proof)=socket_lan_proof(&request,&c).filter(|p|Some(p)==access_proof.as_ref())else{respond(&mut c,"403 Forbidden","application/json",br#"{"error":"LAN proof unavailable or changed"}"#);return;};
        let issued=local_registry().lock().unwrap_or_else(|e|e.into_inner()).issue(&proof,local_key(&auth),Instant::now());
        if let Some(token)=issued{
            let body=serde_json::json!({"session_token":token,"expires_sec":local_actions::SESSION_SEC}).to_string();
            respond(&mut c,"200 OK","application/json",body.as_bytes());
        }else{respond(&mut c,"429 Too Many Requests","application/json",br#"{"error":"local session capacity unavailable"}"#);}
        return;
    }
    if line.starts_with("POST /api/local/prepare HTTP/"){
        if !access.local()||qa_readonly()||!same_origin(&request,&c,"prepare")||!current_auth_context(&auth,&request){
            respond(&mut c,"403 Forbidden","application/json",br#"{"error":"verified LAN same-origin confirmation required"}"#);return;
        }
        let (Some(proof),Some(session),Some(raw))=(socket_lan_proof(&request,&c).filter(|p|Some(p)==access_proof.as_ref()),unique_header(&request,"X-Monitor-Local-Session"),unique_header(&request,"X-Monitor-Prepare-Target"))else{
            respond(&mut c,"403 Forbidden","application/json",br#"{"error":"local session or LAN proof unavailable"}"#);return;
        };
        if !local_registry().lock().unwrap_or_else(|e|e.into_inner()).valid(&proof,local_key(&auth),session,Instant::now()){
            respond(&mut c,"403 Forbidden","application/json",br#"{"error":"local session invalid or expired"}"#);return;
        }
        let Some(target)=local_actions::Target::parse(raw)else{respond(&mut c,"400 Bad Request","application/json",br#"{"error":"unsupported local action target"}"#);return;};
        let Some(binding)=prepare_local_binding(&target,&auth)else{respond(&mut c,"409 Conflict","application/json",br#"{"error":"local action protected, unavailable or changed"}"#);return;};
        if !current_auth_context(&auth,&request)||socket_lan_proof(&request,&c).as_ref()!=Some(&proof){respond(&mut c,"403 Forbidden","application/json",br#"{"error":"authorization or LAN proof changed"}"#);return;}
        let issued=local_registry().lock().unwrap_or_else(|e|e.into_inner()).prepare(&proof,local_key(&auth),session,raw,binding,Instant::now());
        if let Some(nonce)=issued{
            let body=serde_json::json!({"nonce":nonce,"expires_sec":local_actions::NONCE_SEC}).to_string();
            respond(&mut c,"200 OK","application/json",body.as_bytes());
        }else{respond(&mut c,"403 Forbidden","application/json",br#"{"error":"local confirmation unavailable"}"#);}
        return;
    }
    let mut local_binding=None;let mut local_proof=None;
    if !line.starts_with("GET "){
        if access.local(){
            let raw=line.split_whitespace().nth(1).unwrap_or("");
            let Some(target)=local_actions::Target::parse(raw)else{burn_local_confirmation(&request);respond(&mut c,"403 Forbidden","application/json",br#"{"error":"unsupported local action"}"#);return;};
            if !same_origin(&request,&c,&target.action())||!current_auth_context(&auth,&request){
                burn_local_confirmation(&request);respond(&mut c,"403 Forbidden","application/json",br#"{"error":"verified LAN same-origin action required"}"#);return;
            }
            let (Some(proof),Some(session),Some(nonce))=(socket_lan_proof(&request,&c).filter(|p|Some(p)==access_proof.as_ref()),unique_header(&request,"X-Monitor-Local-Session"),unique_header(&request,"X-Monitor-Local-Nonce"))else{
                burn_local_confirmation(&request);respond(&mut c,"403 Forbidden","application/json",br#"{"error":"local session and one-use confirmation required"}"#);return;
            };
            local_binding=local_registry().lock().unwrap_or_else(|e|e.into_inner()).consume(&proof,local_key(&auth),session,nonce,raw,Instant::now());
            if local_binding.is_none()||!current_auth_context(&auth,&request){respond(&mut c,"403 Forbidden","application/json",br#"{"error":"local confirmation invalid, expired or reused"}"#);return;}
            local_proof=Some(proof);
        }else if matches!(auth,AuthState::Disabled){
            burn_local_confirmation(&request);respond(&mut c,"403 Forbidden","application/json",br#"{"error":"local maintenance is read-only; verified LAN or authorization required"}"#);return;
        }
    }
    if line.starts_with("GET /api/devices HTTP/"){
        // Authenticated or directly verified LAN only. Loopback maintenance
        // cannot expose private client inventory through a local proxy.
        if !access.devices(){clear_device_cache(&s);respond(&mut c,"403 Forbidden","application/json",br#"{"error":"device inventory requires verified direct LAN or enabled authorization","reason":"lan_unverified"}"#);return;}
        let root=telemetry_path("");
        let native=std::env::var("CUDY_MONITOR_NATIVE_APK").ok().as_deref()==Some("1")||platform()=="OpenWrt";
        let result={let cache=device_cache(&s);let mut cache=cache.lock().unwrap_or_else(|e|e.into_inner());cache.response(&root,native,access.label())};
        match device_access(&request,&c){
            Ok((after,proof)) if after.label()==access.label()&&proof==access_proof=>{},
            Ok(_)=>{clear_device_cache(&s);respond(&mut c,"403 Forbidden","application/json",br#"{"error":"device inventory access changed; refresh","reason":"access_changed"}"#);return;},
            Err((status,body))=>{clear_device_cache(&s);respond(&mut c,status,"application/json",body);return;}
        }
        respond(&mut c,"200 OK","application/json",result.as_bytes());return;
    }
    if line.starts_with("POST /api/auth/enable HTTP/"){
        if access!=lan_access::Access::VerifiedLan||local_binding.as_deref()!=Some("auth-disabled")||!local_action_still_allowed(local_binding.as_deref(),local_proof.as_ref(),&auth,&request,&c){
            respond(&mut c,"409 Conflict","application/json",br#"{"error":"authorization already enabled or verified local confirmation required"}"#);return;
        }
        if !same_origin(&request,&c,"auth-enable"){respond(&mut c,"403 Forbidden","application/json",br#"{"error":"same-origin confirmation required"}"#);return;}
        // Durable marker first. Failure locks access for local recovery; never
        // silently returns to anonymous control.
        match create_auth_token_at(&auth_path()){
            Ok(key)=>{
                *AUTH_STATE_LOCK.lock().unwrap_or_else(|e|e.into_inner())=true;
                clear_local_sessions();clear_device_cache(&s);
                let body=serde_json::json!({"enabled":true,"key":key}).to_string();
                respond(&mut c,"200 OK","application/json",body.as_bytes());
            }
            Err(_)=>{clear_local_sessions();clear_device_cache(&s);respond(&mut c,"503 Service Unavailable","application/json",br#"{"error":"authorization setup failed; recover through administrator shell"}"#);}
        }
        return;
    }
    if line.starts_with("POST /api/auth/disable HTTP/"){
        if access.local()&&(local_binding.as_deref()!=Some("auth-enabled")||!local_action_still_allowed(local_binding.as_deref(),local_proof.as_ref(),&auth,&request,&c)){respond(&mut c,"403 Forbidden","application/json",br#"{"error":"local authorization confirmation required"}"#);return;}
        if !same_origin(&request,&c,"auth-disable"){
            respond(&mut c,"403 Forbidden","application/json",br#"{"error":"same-origin confirmation required"}"#);return;
        }
        let mut was_enabled=AUTH_STATE_LOCK.lock().unwrap_or_else(|e|e.into_inner());
        match disable_auth_at(&auth_path()){
            Ok(())=>{*was_enabled=false;drop(was_enabled);clear_local_sessions();clear_device_cache(&s);respond(&mut c,"200 OK","application/json",br#"{"enabled":false}"#);},
            Err(_)=>respond(&mut c,"503 Service Unavailable","application/json",br#"{"error":"could not disable authorization"}"#),
        }
        return;
    }
    if line.starts_with("GET /api/service/action-status HTTP/"){
        let body=service_action_json(&s);
        respond(&mut c,"200 OK","application/json",body.as_bytes());return;
    }
    if line.starts_with("GET /api/logs HTTP/") || line.starts_with("GET /api/logs?source="){
        let target=line.split_whitespace().nth(1).unwrap_or("");
        let args=target.strip_prefix("/api/logs?source=").unwrap_or("monitor");
        let mut values=args.split('&');
        let source=values.next().unwrap_or("monitor");
        if access==lan_access::Access::LocalMaintenance&&source!="monitor"{respond(&mut c,"403 Forbidden","application/json",br#"{"error":"verified LAN or authorization required for system logs"}"#);return;}
        // Only the explicit value "1" enables showing routine ndmc sessions.
        let include_cli_sessions=values.any(|part|part=="include_cli_sessions=1");
        let body=match source{
            "monitor"=>logs_json(&s),
            "system"|"updates"=>diagnostics_json(source,include_cli_sessions),
            _=>{respond(&mut c,"400 Bad Request","application/json",br#"{"error":"invalid log source"}"#);return;}
        };
        respond(&mut c,"200 OK","application/json",body.as_bytes());return;
    }
    if line.starts_with("GET /api/network-history HTTP/") || line.starts_with("GET /api/network-history?iface="){
        let iface=line.split_whitespace().nth(1).unwrap_or("").strip_prefix("/api/network-history?iface=").unwrap_or("eth2.4");
        if !valid_iface(iface) || !(matches!(iface,"eth2.4"|"br0"|"ra9"|"ra1") || nets().contains_key(iface)){respond(&mut c,"400 Bad Request","application/json",b"{\"error\":\"unsupported interface\"}");return;}
        let body=network_history_json(&s,iface);
        respond(&mut c,"200 OK","application/json",body.as_bytes());return;
    }
    if line.starts_with("GET /api/history HTTP/"){
        let body=history_json(&s);
        respond(&mut c,"200 OK","application/json",body.as_bytes());return;
    }
    if line.starts_with("GET /api/packages HTTP/"){
        let body=packages_json();
        respond(&mut c,"200 OK","application/json",body.as_bytes());return;
    }
    if line.starts_with("GET /api/services HTTP/"){
        let pid_load={let state=s.lock().unwrap_or_else(|e|e.into_inner());if state.last.elapsed().as_secs()<=6{state.pid_usage.clone()}else{HashMap::new()}};
        let up=telemetry_read("/proc/uptime").split_whitespace().next()
            .and_then(|x|x.parse::<f64>().ok()).filter(|v|v.is_finite()&&*v>=0.0).unwrap_or(f64::NAN);
        let body=services_json(&pid_load,up,access);
        respond(&mut c,"200 OK","application/json",body.as_bytes());return;
    }
    if line.starts_with("GET /api/status HTTP/"){
        let body=data(&s,access);
        respond(&mut c,"200 OK","application/json",body.as_bytes());return;
    }
    if line.starts_with("GET /api/update/check HTTP/"){
        if access==lan_access::Access::LocalMaintenance{respond(&mut c,"403 Forbidden","application/json",br#"{"error":"verified LAN or authorization required for updater"}"#);return;}
        let Some(snapshot)=signed_update::snapshot()else{respond(&mut c,"503 Service Unavailable","application/json",br#"{"error":"signed update channel not installed on this platform"}"#);return;};
        let Some((latest,current))=signed_update::check(&snapshot)else{respond(&mut c,"503 Service Unavailable","application/json",br#"{"error":"signed update manifest or protocol unavailable"}"#);return;};
        let running=env!("CARGO_PKG_VERSION");let mismatch=current!=running;
        let available=signed_update::matches_target(&latest,&current,running,&latest);
        let body=serde_json::json!({"latest":latest,"current":current,"running":running,"available":available,"restart_required":mismatch,"verified":true}).to_string();
        respond(&mut c,"200 OK","application/json",body.as_bytes());return;
    }
    if line.starts_with("GET /api/update/rollback-check HTTP/"){
        if access==lan_access::Access::LocalMaintenance{respond(&mut c,"403 Forbidden","application/json",br#"{"error":"verified LAN or authorization required for updater"}"#);return;}
        let Some(snapshot)=signed_update::snapshot()else{respond(&mut c,"503 Service Unavailable","application/json",br#"{"error":"signed rollback channel not installed on this platform"}"#);return;};
        let Some((previous,current))=signed_update::rollback_check(&snapshot)else{respond(&mut c,"503 Service Unavailable","application/json",br#"{"error":"confirmed previous signed generation or pristine configuration unavailable"}"#);return;};
        let running=env!("CARGO_PKG_VERSION");let available=signed_update::matches_rollback(&previous,&current,running,&current,&previous);
        let body=serde_json::json!({"previous":previous,"current":current,"running":running,"available":available,"verified":true}).to_string();
        respond(&mut c,"200 OK","application/json",body.as_bytes());return;
    }
    // Service actions are strictly allowlisted and disabled unless opted in on the router.
    if line.starts_with("POST /api/services/bulk"){
        let target=line.split_whitespace().nth(1).unwrap_or("");
        let rest=target.strip_prefix("/api/services/bulk/").unwrap_or("");
        let (path,_)=rest.split_once('?').unwrap_or((rest,""));
        if !matches!(path,"start"|"stop"|"restart"){
            respond(&mut c,"404 Not Found","application/json",b"{\"error\":\"unsupported bulk action\"}");return;
        }
        let verb=path;
        if !service_actions_enabled_for(access) {
            respond(&mut c,"403 Forbidden","application/json",b"{\"error\":\"service control disabled\"}");return;
        }
        let expected_header=format!("bulk-{verb}");
        if !same_origin(&request,&c,&expected_header){
            respond(&mut c,"403 Forbidden","application/json",b"{\"error\":\"same-origin confirmation required\"}");return;
        }
        let snapshot=discover_service_snapshot();
        if snapshot.scan_status!="complete"{
            respond(&mut c,"503 Service Unavailable","application/json",b"{\"error\":\"service inventory unavailable\"}");return;
        }
        let (affected,skipped)=bulk_targets(&snapshot.services,verb);
        if affected.is_empty(){
            respond(&mut c,"409 Conflict","application/json",b"{\"error\":\"no service needs this action\"}");return;
        }
        let Some(local_actions::Target::Bulk{verb:confirmed_verb,ids:confirmed_ids})=local_actions::Target::parse(target)else{
            respond(&mut c,"400 Bad Request","application/json",br#"{"error":"exact canonical affected service IDs required"}"#);return;
        };
        if confirmed_verb!=verb||!affected_ids_match(&affected,&confirmed_ids)||!binding_matches(local_binding.as_deref(),bulk_binding(&affected))||!local_action_still_allowed(local_binding.as_deref(),local_proof.as_ref(),&auth,&request,&c){
            respond(&mut c,"409 Conflict","application/json",br#"{"error":"confirmed affected service set changed; prepare again"}"#);return;
        }
        if SERVICE_BUSY.swap(true,std::sync::atomic::Ordering::SeqCst){
            respond(&mut c,"409 Conflict","application/json",b"{\"error\":\"another action is running\"}");return;
        }
        let ids:Vec<String>=affected.iter().map(|s|s.id.clone()).collect();
        let plan:Vec<(String,String,Vec<u32>)>=affected.iter()
            .map(|s|(s.id.clone(),s.script.clone(),s.pids.clone())).collect();
        let action_id={
            let mut st=s.lock().unwrap_or_else(|e|e.into_inner());
            let id=st.boot.elapsed().as_millis() as u64;
            st.service_action=Some(ServiceAction{id,name:"все службы".into(),verb:verb.into(),
                state:"running".into(),detail:"Команда отправлена".into()});id
        };
        let state=Arc::clone(&s);
        let verb_owned=verb.to_string();
        thread::spawn(move||{
            let mut done=0usize;
            let mut failed=0usize;
            let mut notes:Vec<String>=Vec::new();
            for (id,script,before) in plan{
                let ran=run_service_script(&script,&verb_owned,Duration::from_secs(10));
                let after=pids_for_service(&id);
                let ok=ran.is_ok() && after.as_deref().map(|pids|match verb_owned.as_str(){
                    "stop"=>pids.is_empty(),
                    "start"=>!pids.is_empty(),
                    _=>service_restarted(&before,pids),
                }).unwrap_or(false);
                if ok{done+=1}else{failed+=1;notes.push(id)}
            }
            let detail=format!("все службы: {verb_owned} — выполнено {done}, ошибок {failed}{}",
                if notes.is_empty(){String::new()}else{format!(" ({})",notes.join(", "))});
            {
                let mut st=state.lock().unwrap_or_else(|e|e.into_inner());
                if let Some(a)=st.service_action.as_mut(){
                    if a.id==action_id {
                        a.state=if failed==0{"verified"}else{"failed"}.into();
                        a.detail=detail.clone();
                    }
                }
            }
            record_event(&state,detail);
            SERVICE_BUSY.store(false,std::sync::atomic::Ordering::SeqCst);
        });
        let body=format!("{{\"status\":\"started\",\"verb\":{},\"services\":[{}],\"skipped\":[{}]}}",
            quoted(verb),
            ids.iter().map(|id|quoted(id)).collect::<Vec<_>>().join(","),
            skipped.iter().map(|id|quoted(id)).collect::<Vec<_>>().join(","));
        respond(&mut c,"202 Accepted","application/json",body.as_bytes());return;
    }
    if line.starts_with("POST /api/service/") || line.starts_with("GET /api/service/"){
        let target=line.split_whitespace().nth(1).unwrap_or("");
        let Some(rest)=target.strip_prefix("/api/service/") else{
            respond(&mut c,"400 Bad Request","application/json",b"{\"error\":\"invalid service path\"}");return;
        };
        let (path,query)=rest.split_once('?').unwrap_or((rest,""));
        let mut parts=path.split('/');
        let requested=parts.next().unwrap_or("");
        let verb=parts.next().unwrap_or("");
        if requested.is_empty() || parts.next().is_some(){
            respond(&mut c,"400 Bad Request","application/json",b"{\"error\":\"invalid service path\"}");return;
        }
        // 1.2.27 pages used the short ids "d2k" and "doq"; keep them working.
        let id=requested;
        if line.starts_with("GET "){
            if access==lan_access::Access::LocalMaintenance{respond(&mut c,"403 Forbidden","application/json",br#"{"error":"verified LAN or authorization required for service logs"}"#);return;}
            let services=discover_services();
            let canonical=if id=="doq"&&!services.iter().any(|s|s.id=="doq"){"doqd"}else{id};
            let Some(service)=services.into_iter().find(|s|s.id==canonical) else{
                respond(&mut c,"404 Not Found","application/json",b"{\"error\":\"unknown service\"}");return;
            };
            if verb!="logs"{
                respond(&mut c,"404 Not Found","application/json",b"{\"error\":\"unsupported service request\"}");return;
            }
            let limit=query.split('&').find_map(|part|part.strip_prefix("lines="))
                .and_then(|value|value.parse::<usize>().ok()).unwrap_or(200).clamp(1,400);
            let body=service_logs_json(&service,limit);
            respond(&mut c,"200 OK","application/json",body.as_bytes());return;
        }
        // Authorization is checked before the service is looked up, so a
        // disabled panel or a foreign origin never reveals which units exist.
        if !service_actions_enabled_for(access) {
            respond(&mut c,"403 Forbidden","application/json",b"{\"error\":\"service control disabled\"}");return;
        }
        if !matches!(verb,"start"|"stop"|"restart"|"enable"|"disable"){
            respond(&mut c,"404 Not Found","application/json",b"{\"error\":\"unsupported service action\"}");return;
        }
        if !same_origin(&request,&c,verb){
            respond(&mut c,"403 Forbidden","application/json",b"{\"error\":\"same-origin confirmation required\"}");return;
        }
        let snapshot=discover_service_snapshot();
        if snapshot.scan_status!="complete"{
            respond(&mut c,"503 Service Unavailable","application/json",b"{\"error\":\"service inventory unavailable\"}");return;
        }
        let canonical=if id=="doq"&&!snapshot.services.iter().any(|s|s.id=="doq"){"doqd"}else{id};
        let Some(service)=snapshot.services.into_iter().find(|s|s.id==canonical) else{
            respond(&mut c,"404 Not Found","application/json",b"{\"error\":\"unknown service\"}");return;
        };
        if !service_action_allowed(&service.id,verb){
            respond(&mut c,"403 Forbidden","application/json",b"{\"error\":\"service is protected\"}");return;
        }
        if !service_can_confirm(&service)||((verb=="enable"||verb=="disable")&&!service.enabled_known){
            respond(&mut c,"503 Service Unavailable","application/json",b"{\"error\":\"service status unavailable\"}");return;
        }
        if !binding_matches(local_binding.as_deref(),single_binding(&service))||!local_action_still_allowed(local_binding.as_deref(),local_proof.as_ref(),&auth,&request,&c){
            respond(&mut c,"409 Conflict","application/json",br#"{"error":"confirmed service changed; prepare again"}"#);return;
        }
        if !std::path::Path::new(&service.script).is_file(){
            respond(&mut c,"503 Service Unavailable","application/json",b"{\"error\":\"service script not found\"}");return;
        }
        // Autostart changes are bounded filesystem or platform calls, not daemons.
        if verb=="enable" || verb=="disable" {
            if SERVICE_BUSY.swap(true,std::sync::atomic::Ordering::SeqCst){
                respond(&mut c,"409 Conflict","application/json",b"{\"error\":\"another action is running\"}");return;
            }
            let enabled=verb=="enable";
            let result=service_set_autostart(&service,enabled);
            SERVICE_BUSY.store(false,std::sync::atomic::Ordering::SeqCst);
            match result {
                Ok(())=>{
                    record_event(&s,format!("{}: автозапуск {}",service.name,if enabled{"включён"}else{"выключен"}));
                    let body=format!("{{\"status\":\"ok\",\"service\":{},\"enabled\":{}}}",quoted(&service.id),enabled);
                    respond(&mut c,"200 OK","application/json",body.as_bytes());
                }
                Err(err)=>{
                    record_event(&s,format!("{}: не удалось изменить автозапуск ({})",
                        service.name,err.chars().take(80).collect::<String>()));
                    respond(&mut c,"503 Service Unavailable","application/json",b"{\"error\":\"autostart change failed\"}");
                }
            }
            return;
        }
        // A single outstanding daemon action prevents simultaneous network/DNS
        // disruptions.
        if SERVICE_BUSY.swap(true,std::sync::atomic::Ordering::SeqCst){
            respond(&mut c,"409 Conflict","application/json",b"{\"error\":\"another action is running\"}");return;
        }
        let before_pids=service.pids.clone();
        let action_id={
            let mut st=s.lock().unwrap_or_else(|e|e.into_inner());
            let id=st.boot.elapsed().as_millis() as u64;
            st.service_action=Some(ServiceAction{id,name:service.name.clone(),verb:verb.into(),
                state:"running".into(),detail:"Команда отправлена".into()});id
        };
        let state=Arc::clone(&s);
        let service_id=service.id.clone();
        let service_name=service.name.clone();
        let script=service.script.clone();
        let action=verb.to_string();
        thread::spawn(move||{
            let mut timed_out=false;
            let mut exit_ok=false;
            let mut problem=String::new();
            match Command::new(&script).arg(&action)
                .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null()).spawn(){
                Ok(mut child)=>{
                    let deadline=Instant::now()+Duration::from_secs(15);
                    loop {
                        match child.try_wait(){
                            Ok(Some(status))=>{exit_ok=status.success();break;}
                            Ok(None) if Instant::now()<deadline=>thread::sleep(Duration::from_millis(200)),
                            Ok(None)=>{
                                timed_out=true;let _=child.kill();let _=child.wait();break;
                            }
                            Err(err)=>{problem=err.to_string();let _=child.kill();let _=child.wait();break;}
                        }
                    }
                }
                Err(err)=>problem=err.to_string()
            }
            // Confirm state separately from init script exit code, allowing
            // a few seconds for daemons to initialize or disappear.
            let expected=action!="stop";
            let mut after_pids=pids_for_service(&service_id);
            let matches=|pids:Option<&[u32]>|pids.map(|pids|!pids.is_empty()==expected&&
                (action!="restart"||service_restarted(&before_pids,pids))).unwrap_or(false);
            if exit_ok {
                for _ in 0..12 {
                    if matches(after_pids.as_deref()){break;}
                    thread::sleep(Duration::from_millis(400));
                    after_pids=pids_for_service(&service_id);
                }
            }
            let verified=exit_ok&&matches(after_pids.as_deref());
            let running=after_pids.as_ref().map(|p|!p.is_empty()).unwrap_or(false);
            let restarted=after_pids.as_deref().map(|p|service_restarted(&before_pids,p)).unwrap_or(false);
            let detail=if verified{
                format!("{service_name}: состояние подтверждено ({})",if running{"работает"}else{"остановлен"})
            }else if timed_out{
                format!("{service_name}: превышено 15 секунд; состояние не подтверждено")
            }else if !exit_ok {
                format!("{service_name}: команда завершилась ошибкой {}",problem.chars().take(80).collect::<String>())
            }else if after_pids.is_none(){
                format!("{service_name}: источник состояния недоступен; результат не подтверждён")
            }else if action=="restart" && !restarted {
                format!("{service_name}: перезапуск не подтверждён — PID процесса не изменился")
            }else{
                format!("{service_name}: команда выполнена, но процесс не перешёл в ожидаемое состояние")
            };
            {
                let mut st=state.lock().unwrap_or_else(|e|e.into_inner());
                if let Some(a)=st.service_action.as_mut(){
                    if a.id==action_id {
                        a.state=if verified{"verified"}else{"failed"}.into();
                        a.detail=detail.clone();
                    }
                }
            }
            record_event(&state,detail);
            SERVICE_BUSY.store(false,std::sync::atomic::Ordering::SeqCst);
        });
        respond(&mut c,"202 Accepted","application/json",b"{\"status\":\"started\"}");return;
    }
    if line.starts_with("POST /api/update/apply"){
        if !update_actions_enabled_for(access){respond(&mut c,"403 Forbidden","application/json",br#"{"error":"signed web update channel unavailable or disabled"}"#);return;}
        let raw=line.split_whitespace().nth(1).unwrap_or("");
        let Some(local_actions::Target::UpdateApply{version})=local_actions::Target::parse(raw)else{respond(&mut c,"400 Bad Request","application/json",br#"{"error":"exact confirmed version required"}"#);return;};
        if !same_origin(&request,&c,"apply"){respond(&mut c,"403 Forbidden","application/json",br#"{"error":"origin mismatch"}"#);return;}
        let Some((snapshot,binding))=update_binding(&version)else{respond(&mut c,"409 Conflict","application/json",br#"{"error":"signed target or running version changed; check again"}"#);return;};
        if !binding_matches(local_binding.as_deref(),Some(binding))||!current_auth_context(&auth,&request)||!local_action_still_allowed(local_binding.as_deref(),local_proof.as_ref(),&auth,&request,&c){respond(&mut c,"409 Conflict","application/json",br#"{"error":"confirmed updater target or authorization changed; prepare again"}"#);return;}
        // Exact version is passed as one fixed positional argument; the signed
        // updater must revalidate that same version against the manifest under
        // its lock. No arbitrary shell contents or caller-supplied path.
        if UPDATE_BUSY.swap(true,std::sync::atomic::Ordering::SeqCst){respond(&mut c,"409 Conflict","application/json",br#"{"error":"update already running"}"#);return;}
        match snapshot.spawn_apply(&version){
            Some(mut child)=>{thread::spawn(move||{let _=child.wait();UPDATE_BUSY.store(false,std::sync::atomic::Ordering::SeqCst);});respond(&mut c,"202 Accepted","application/json",b"{\"status\":\"started\"}");},
            None=>{UPDATE_BUSY.store(false,std::sync::atomic::Ordering::SeqCst);respond(&mut c,"409 Conflict","application/json",br#"{"error":"signed updater snapshot or context changed; check again"}"#);},
        };return;
    }
    if line.starts_with("POST /api/update/rollback"){
        if !update_actions_enabled_for(access){respond(&mut c,"403 Forbidden","application/json",br#"{"error":"signed web rollback channel unavailable or disabled"}"#);return;}
        let raw=line.split_whitespace().nth(1).unwrap_or("");
        let Some(local_actions::Target::UpdateRollback{current,previous})=local_actions::Target::parse(raw)else{respond(&mut c,"400 Bad Request","application/json",br#"{"error":"exact confirmed current and previous signed versions required"}"#);return;};
        if !same_origin(&request,&c,"rollback"){respond(&mut c,"403 Forbidden","application/json",br#"{"error":"origin mismatch"}"#);return;}
        let Some((snapshot,binding))=rollback_binding(&current,&previous)else{respond(&mut c,"409 Conflict","application/json",br#"{"error":"signed current or previous generation changed; check again"}"#);return;};
        if !binding_matches(local_binding.as_deref(),Some(binding))||!current_auth_context(&auth,&request)||!local_action_still_allowed(local_binding.as_deref(),local_proof.as_ref(),&auth,&request,&c){respond(&mut c,"409 Conflict","application/json",br#"{"error":"confirmed rollback pair or authorization changed; prepare again"}"#);return;}
        if UPDATE_BUSY.swap(true,std::sync::atomic::Ordering::SeqCst){respond(&mut c,"409 Conflict","application/json",br#"{"error":"update already running"}"#);return;}
        match snapshot.spawn_rollback(&current,&previous){
            Some(mut child)=>{thread::spawn(move||{let _=child.wait();UPDATE_BUSY.store(false,std::sync::atomic::Ordering::SeqCst);});respond(&mut c,"202 Accepted","application/json",b"{\"status\":\"started\"}");},
            None=>{UPDATE_BUSY.store(false,std::sync::atomic::Ordering::SeqCst);respond(&mut c,"409 Conflict","application/json",br#"{"error":"signed updater snapshot or context changed; check again"}"#);},
        };return;
    }
    respond(&mut c,"404 Not Found","text/plain",b"Not found");
}
fn main()->std::io::Result<()>{
    if std::env::args().nth(1).as_deref()==Some("--version"){
        println!("cudy-monitor-pro {}",env!("CARGO_PKG_VERSION"));return Ok(());
    }
    // Read-only fixed Home probe for trusted extracted package installers.
    // The Rust parent owns the timeout even when firmware lacks timeout(1).
    let args:Vec<String>=std::env::args().collect();
    if matches!(args.get(1).map(String::as_str),Some("--home-lan-detect"|"--home-lan-validate")){
        let requested=match (args[1].as_str(),args.len()){
            ("--home-lan-detect",3)=>None,("--home-lan-validate",4)=>Some(args[3].as_str()),
            _=>return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput,"Expected fixed platform native|entware and optional canonical IPv4")),
        };
        let ip=lan_access::provisioning_cli(&args[2],requested).ok_or_else(||std::io::Error::new(std::io::ErrorKind::PermissionDenied,"Verified Home unavailable; use local maintenance"))?;
        println!("{ip}");return Ok(());
    }
    // First-time provisioning/recovery runs in a local administrative shell.
    if std::env::args().nth(1).as_deref()==Some("--enable-auth"){
        if std::env::var("CUDY_MONITOR_QA_READONLY").ok().as_deref()==Some("1"){
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied,"read-only QA instance"));
        }
        // Release provisioning must run in a router administrator shell. Linux
        // effective UID is the second value on the Uid row; unknown denies.
        if !cfg!(debug_assertions) && telemetry_read("/proc/self/status").lines().find(|line|line.starts_with("Uid:"))
            .and_then(|line|line.split_whitespace().nth(2))!=Some("0"){
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied,"local root shell required"));
        }
        let path=auth_path();
        if matches!(auth_state_at(&path),AuthState::Enabled(_)){
            return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists,"authorization already enabled"));
        }
        let key=create_auth_token_at(&path)?;
        println!("{key}");return Ok(());
    }
    // Standalone diagnostic: no listener, sampler, auth or updater is initialized.
    if std::env::args().nth(1).as_deref()==Some("--sensor-probe"){
        let readings=temps();
        let (cpu,wifi)=sensor_roles(&readings);
        let value=|v:Option<f64>|v.map(|x|format!("{x:.1}")).unwrap_or_else(||"null".into());
        let sensors=readings.iter().map(|(name,c)|format!("{{\"name\":{},\"c\":{c:.1}}}",quoted(name))).collect::<Vec<_>>().join(",");
        println!("{{\"cpu\":{},\"wifi\":{},\"sensors\":[{}]}}",value(cpu),value(wifi),sensors);
        return Ok(());
    }
    let addr=std::env::var("CUDY_MONITOR_BIND").unwrap_or_else(|_|"127.0.0.1:8237".into());
    if std::env::var("CUDY_MONITOR_QA_READONLY").ok().as_deref()==Some("1") && addr!="127.0.0.1:8238" {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied,"QA requires loopback port 8238"));
    }
    // Migrate old installations with existing (even malformed) key files.
    // If migration cannot persist protection, refuse to start instead of opening.
    if !matches!(auth_state(),AuthState::Disabled){ensure_auth_marker(&auth_path())?;}
    let bind_ip:std::net::IpAddr=addr.rsplit_once(':').and_then(|(ip,_)|ip.parse().ok())
        .ok_or_else(||std::io::Error::new(std::io::ErrorKind::InvalidInput,"Invalid bind address"))?;
    if !(bind_ip.is_loopback() || match bind_ip {std::net::IpAddr::V4(v)=>v.is_private() && !v.is_unspecified(),std::net::IpAddr::V6(_)=>false}) {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied,"Monitor must bind to a specific LAN or loopback address"));
    }
    let start=Instant::now();
    let initial_cpu=cpu();let own_resources=health::OwnResources::new(own_ticks(),own_rss(),own_binary());
    let disk_reading=disk();let mut alerts=health::Alerts::default();
    let memory=mem_detail();
    alerts.observe(0,(None,"warming"),(memory.percent,memory.quality),Some((disk_reading.percent,disk_reading.quality,disk_metric_source(disk_reading.path))));
    let state=Arc::new(Mutex::new(State{device_cache:Arc::new(Mutex::new(devices::DeviceCache::new())),service_action:None,cpu:initial_cpu,core_ticks:core_ticks(),current_cores:Vec::new(),events:VecDeque::from([(0,String::from("Монитор запущен; история находится в RAM"))]),own_resources,alerts,diagnostics:diagnostics::Diagnostics::default(),disk_reading,disk_at:start,pid_ticks:HashMap::new(),pid_usage:HashMap::new(),nets:nets(),last:start,history_at:start,boot:start,history:VecDeque::with_capacity(HISTORY_POINTS),net_histories:HashMap::new(),current_cpu:None,cpu_quality:"warming",current_network:Vec::new()}));
    let sampler=Arc::clone(&state);
    thread::spawn(move || loop {thread::sleep(Duration::from_secs(2));sample(&sampler);});
    // One fixed passive collector, independent of the two-second resource sampler.
    // Debug fixtures never consult the host journal.
    let diagnostics_sampler=Arc::clone(&state);
    thread::spawn(move || loop {
        let fixture_path=telemetry_path("/proc/monitor-diagnostics-log");
        let fixture=fixture_path!="/proc/monitor-diagnostics-log";
        let native=std::env::var("CUDY_MONITOR_NATIVE_APK").ok().as_deref()==Some("1");
        let reading=if fixture{diagnostics::fixture(&fixture_path,native)}else{diagnostics::collect(native)};
        {let mut s=diagnostics_sampler.lock().unwrap_or_else(|e|e.into_inner());let at=s.boot.elapsed().as_secs();s.diagnostics.observe(at,reading);}
        thread::sleep(Duration::from_secs(if fixture{2}else{diagnostics::INTERVAL_SEC}));
    });
    let listener=TcpListener::bind(&addr)?;
    // A fixed number of workers avoids unbounded thread and memory growth.
    let (tx,rx)=sync_channel::<TcpStream>(16);
    let rx=Arc::new(Mutex::new(rx));
    for _ in 0..4 {
        let state=Arc::clone(&state);
        let rx=Arc::clone(&rx);
        thread::spawn(move||loop {
            let stream=match rx.lock().unwrap_or_else(|e|e.into_inner()).recv(){Ok(s)=>s,Err(_)=>break};
            handle(stream,Arc::clone(&state));
        });
    }
    println!("Cudy Monitor Pro listening at {addr}");
    for incoming in listener.incoming(){
        if let Ok(mut stream)=incoming {
            match tx.try_send(stream){
                Ok(())=>{},
                Err(TrySendError::Full(mut conn))=>{
                    respond(&mut conn,"503 Service Unavailable","text/plain",b"Busy");
                },
                Err(TrySendError::Disconnected(_))=>break,
            }
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn sensor_roles_do_not_guess(){
        assert_eq!(sensor_role("hwmon:mt7981:temp1"),Some("cpu"));
        assert_eq!(sensor_role("hwmon:mt76:temp1"),None);
        assert_eq!(sensor_role("thermal:wifi-phy0"),Some("wifi"));
        assert_eq!(sensor_role("hwmon:hwmon0:temp1"),None);
        let readings=vec![("thermal:cpu".into(),66.0),("thermal:wifi".into(),58.0)];
        assert_eq!(sensor_roles(&readings),(Some(66.0),Some(58.0)));
    }
    #[test] fn netis_n6_wifi_is_not_cpu(){
        let readings=vec![("hwmon:mt7915_phy0:temp1".into(),47.0),("hwmon:mt7915_phy1:temp1".into(),47.0)];
        assert_eq!(sensor_roles(&readings),(None,Some(47.0)));
        assert!(readings.iter().all(|(name,_)|sensor_role(name)==Some("wifi")));
    }
    #[test] fn sensor_millidegree_validation(){
        assert!(valid_millidegrees(47000));
        assert!(valid_millidegrees(66000));
        assert!(!valid_millidegrees(-1));
        assert!(!valid_millidegrees(0));
        assert!(!valid_millidegrees(200000));
        assert!(!valid_millidegrees(i64::MAX));
    }

    #[test] fn log_tail_handles_big_and_invalid_files(){
        let dir=std::env::temp_dir().join(format!("cudy-tail-{}",std::process::id()));
        let _=fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path=dir.join("big.log");
        let mut data=String::new();
        for i in 0..2000{data.push_str(&format!("line {i}\n"))}
        fs::write(&path,data.as_bytes()).unwrap();
        let text=read_tail(path.to_str().unwrap(),4096);
        assert!(text.len()<=4096, "{}",text.len());
        assert!(text.contains("line 1999"),"{text}");
        assert!(!text.contains("line 0\n"),"the head must be dropped");
        // Invalid UTF-8 must not turn the whole answer into an empty string.
        let mixed=dir.join("mixed.log");
        fs::write(&mixed,[b"ok line\n".as_slice(),&[0xff,0xfe],b" after\n"].concat()).unwrap();
        let text=read_tail(mixed.to_str().unwrap(),4096);
        assert!(text.contains("ok line"),"{text}");
        assert!(text.contains("after"),"{text}");
        assert_eq!(read_tail(dir.join("missing.log").to_str().unwrap(),100),"");
        let lines=log_file_lines(path.to_str().unwrap(),2);
        assert_eq!(lines.len(),2);
        assert!(lines[1].contains("line 1999"),"{:?}",lines);
        let _=fs::remove_dir_all(&dir);
    }
    #[test] fn service_logs_fall_back_to_the_system_journal(){
        assert_eq!(tail_lines("a\n\nb\nc",2),vec!["b","c"]);
        assert_eq!(tail_lines("a\nb",5),vec!["a","b"]);
        assert!(tail_lines("",5).is_empty());
        let needles=vec!["doqd".to_string(),"dns-over-quic".to_string()];
        assert!(log_matches("Jan 1 doqd[1180]: started", &needles));
        assert!(log_matches("DNS-OVER-QUIC listener ready", &needles));
        assert!(!log_matches("lighttpd: access log", &needles));
        let short=vec!["ab".to_string()];
        assert!(!log_matches("ab ab", &short),"two-letter needles are ignored");
        let hyphen=vec!["doq-web".to_string()];
        assert!(log_matches("root: Started keenetic-doq web service from .", &hyphen),
            "a hyphenated unit id also matches its spaced form");
        let dir=std::env::temp_dir().join(format!("cudy-logdir-{}",std::process::id()));
        let _=fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(newest_log_file(dir.to_str().unwrap()),None);
        fs::write(dir.join("a.log"),"first").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        fs::write(dir.join("b.log"),"second").unwrap();
        let newest=newest_log_file(dir.to_str().unwrap()).unwrap();
        assert!(newest.ends_with("b.log"),"{newest}");
        let _=fs::remove_dir_all(&dir);
    }
    #[test] fn package_inventory_parses_opkg_lines(){
        assert_eq!(parse_package_line("busybox - 1.37.0-6"),
            Some(("busybox".into(),"1.37.0-6".into(),String::new())));
        assert_eq!(parse_package_line("busybox - 1.37.0-6 - 1.38.0-5"),
            Some(("busybox".into(),"1.37.0-6".into(),"1.38.0-5".into())));
        assert_eq!(parse_package_line("malformed"),None);
        assert_eq!(parse_package_line(" - 1.0"),None);
        assert_eq!(parse_package_line("bad name - 1.0"),None);
        assert_eq!(parse_package_line("libc - "),None);
        assert!(valid_package_name("libc"));
        assert!(valid_package_name("kmod-ndms"));
        assert!(!valid_package_name("a b"));
        assert!(!valid_package_name(""));
    }
    #[test] fn d2k_state_is_read_from_its_own_file(){
        let state=r#"{"busy":"","current":"d2k-1","arch":"arm64","auto":true,"checked_utc":1700,"check_ok":true,"latest":{"release_id":"d2k-2","version":"v2"}}"#;
        let json=d2k_app_json(state).expect("state must parse");
        assert!(json.contains("\"current\":\"d2k-1\""),"{json}");
        assert!(json.contains("\"latest\":\"d2k-2\""),"{json}");
        assert!(json.contains("\"up_to_date\":false"),"{json}");
        assert!(json.contains("\"auto_update\":true"),"{json}");
        assert!(json.contains("\"update_supported\":true"),"{json}");
        let same=r#"{"current":"d2k-2","latest":{"release_id":"d2k-2"}}"#;
        assert!(d2k_app_json(same).unwrap().contains("\"up_to_date\":true"));
        assert_eq!(d2k_app_json(""),None);
        assert_eq!(d2k_app_json("not json"),None);
        assert_eq!(d2k_app_json("{}"),None);
    }
    #[test] fn bulk_actions_skip_protected_and_oneshot(){
        let make=|id:&str,running:bool,daemon:bool,protected:bool|ServiceInfo{
            id:id.into(),name:id.into(),desc:String::new(),category:"extra",manager:"entware",
            script:format!("/tmp/{id}"),running,enabled:true,enabled_known:true,daemon,status_known:true,protected,
            pids:if running{vec![1]}else{Vec::new()}};
        let services=vec![
            make("dropbear",true,true,true),
            make("doqd",true,true,true),
            make("cudy-monitor",true,true,true),
            make("kmod_config",false,false,false),
            make("d2k",true,true,false),
            make("lighttpd",false,true,false),
        ];
        let (stop,skipped)=bulk_targets(&services,"stop");
        assert_eq!(stop.iter().map(|s|s.id.as_str()).collect::<Vec<_>>(),vec!["d2k"]);
        for name in ["dropbear","doqd","cudy-monitor","kmod_config","lighttpd"]{
            assert!(skipped.contains(&name.to_string()),"{name} must be skipped");
        }
        let (start,_)=bulk_targets(&services,"start");
        assert_eq!(start.iter().map(|s|s.id.as_str()).collect::<Vec<_>>(),vec!["lighttpd"]);
        let (restart,_)=bulk_targets(&services,"restart");
        assert_eq!(restart.iter().map(|s|s.id.as_str()).collect::<Vec<_>>(),vec!["d2k"]);
    }
    #[test] fn local_confirmation_binds_exact_affected_set(){
        let dir=std::env::temp_dir().join(format!("monitor-local-binding-{}",std::process::id()));
        let _=fs::remove_dir_all(&dir);fs::create_dir_all(&dir).unwrap();
        let make=|id:&str|{let path=dir.join(id);fs::write(&path,"#!/bin/sh\nexit 0\n").unwrap();ServiceInfo{
            id:id.into(),name:id.into(),desc:id.into(),category:"extra",manager:"entware",script:path.to_string_lossy().to_string(),
            running:true,enabled:true,enabled_known:true,daemon:true,status_known:true,protected:service_protected(id),pids:vec![10]}};
        let d2k=make("d2k");let other=make("sample");let replacement=make("replacement");
        assert!(service_action_allowed("d2k","restart"));
        assert!(!service_action_allowed("doqd","restart"));assert!(!service_action_allowed("dropbear","stop"));
        // A displayed confirmation cannot be silently re-bound at prepare to
        // a different same-count group discovered after the UI dialog.
        let local_actions::Target::Bulk{ids,..}=local_actions::Target::parse("/api/services/bulk/restart?confirm=2&ids=d2k,sample").unwrap()else{panic!("bulk target")};
        assert!(affected_ids_match(&[other.clone(),d2k.clone()],&ids));
        assert!(!affected_ids_match(&[d2k.clone(),replacement.clone()],&ids));
        assert!(!affected_ids_match(&[d2k.clone(),d2k.clone()],&ids));
        let confirmed=bulk_binding(&[d2k.clone(),other.clone()]).unwrap();
        assert!(binding_matches(Some(&confirmed),bulk_binding(&[other.clone(),d2k.clone()])));
        assert!(!binding_matches(Some(&confirmed),bulk_binding(&[d2k.clone(),replacement])));
        let binding=single_binding(&d2k).unwrap();
        fs::write(&d2k.script,"#!/bin/sh\nexit 1\n# changed\n").unwrap();
        assert!(!binding_matches(Some(&binding),single_binding(&d2k)));
        let _=fs::remove_dir_all(&dir);
    }
    #[test] fn bulk_actions_are_capped(){
        let services:Vec<ServiceInfo>=(0..25).map(|i|ServiceInfo{
            id:format!("svc{i}"),name:format!("svc{i}"),desc:String::new(),category:"extra",
            manager:"entware",script:format!("/tmp/svc{i}"),running:true,enabled:true,enabled_known:true,
            daemon:true,status_known:true,protected:false,pids:vec![i as u32+1]}).collect();
        let (affected,_)=bulk_targets(&services,"stop");
        assert_eq!(affected.len(),20,"a bulk action must stay bounded");
    }
    #[test] fn bulk_script_runner_reports_failures_and_timeouts(){
        let dir=std::env::temp_dir().join(format!("cudy-bulk-{}",std::process::id()));
        let _=fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let ok=dir.join("ok.sh");fs::write(&ok,"#!/bin/sh\nexit 0\n").unwrap();
        let bad=dir.join("bad.sh");fs::write(&bad,"#!/bin/sh\nexit 3\n").unwrap();
        let slow=dir.join("slow.sh");fs::write(&slow,"#!/bin/sh\nsleep 5\n").unwrap();
        for path in [&ok,&bad,&slow]{fs::set_permissions(path,fs::Permissions::from_mode(0o755)).unwrap();}
        assert!(run_service_script(ok.to_str().unwrap(),"start",Duration::from_secs(2)).is_ok());
        assert!(run_service_script(bad.to_str().unwrap(),"start",Duration::from_secs(2)).is_err());
        assert!(run_service_script(slow.to_str().unwrap(),"start",Duration::from_millis(300)).is_err());
        let _=fs::remove_dir_all(&dir);
    }
    #[test] fn protected_services_cannot_be_switched_off(){
        for id in ["cudy-monitor","cudy-monitor-pro","dropbear","network","dnsmasq","odhcpd","firewall","doqd","doq","doq-web"]{
            assert!(service_protected(id));
            for verb in ["start","stop","restart","enable","disable"]{
                assert!(!service_action_allowed(id,verb),"{id}/{verb}");
            }
        }
        assert!(service_action_allowed("lighttpd","stop"));
        assert!(service_action_allowed("d2k","disable"));
        assert!(!service_action_allowed("lighttpd","unknown"));
    }
    #[test] fn autostart_toggles_the_executable_bit_on_entware(){
        let dir=std::env::temp_dir().join(format!("cudy-autostart-{}",std::process::id()));
        let _=fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path=dir.join("S99demo");
        fs::write(&path,"#!/bin/sh\nPROCS=demo\n").unwrap();
        fs::set_permissions(&path,fs::Permissions::from_mode(0o644)).unwrap();
        let service=ServiceInfo{id:"demo".into(),name:"demo".into(),desc:"demo".into(),
            category:"extra",manager:"entware",script:path.to_string_lossy().to_string(),
            running:false,enabled:false,enabled_known:true,daemon:true,status_known:true,protected:false,pids:Vec::new()};
        assert!(service_set_autostart(&service,true).is_ok());
        assert_ne!(fs::metadata(&path).unwrap().permissions().mode()&0o111,0);
        assert!(service_set_autostart(&service,false).is_ok());
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode()&0o111,0);
        let _=fs::remove_dir_all(&dir);
    }
    #[test] fn missing_service_log_is_reported_as_unavailable(){
        let service=ServiceInfo{id:"nosuchservice".into(),name:"nosuchservice".into(),
            desc:String::new(),category:"extra",manager:"entware",
            script:"/nonexistent/S99nosuchservice".into(),
            running:false,enabled:false,enabled_known:true,daemon:true,status_known:true,protected:false,pids:Vec::new()};
        let body=service_logs_json(&service,50);
        assert!(body.contains("\"state\":\"unavailable\""),"{body}");
        assert!(body.contains("\"lines\":[]"),"{body}");
        assert!(body.starts_with("{\"service\":\"nosuchservice\""));
    }
    #[test] fn service_discovery_reads_real_init_scripts(){
        let dir=std::env::temp_dir().join(format!("cudy-services-{}",std::process::id()));
        let _=fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let write=|name:&str,body:&str,mode:u32|{
            let path=dir.join(name);
            fs::write(&path,body).unwrap();
            fs::set_permissions(&path,fs::Permissions::from_mode(mode)).unwrap();
        };
        write("S56doqd","#!/bin/sh\nENABLED=yes\nPROCS=doqd\nDESC=\"DNS-over-QUIC forwarder\"\n. /opt/etc/init.d/rc.func\n",0o755);
        write("S80lighttpd","#!/bin/sh\nENABLED=no\nPROCS=lighttpd\nDESC=$PROCS\n",0o755);
        write("S00kmod_config","#!/bin/sh\necho oneshot\n",0o755);
        write("S70disabled","#!/bin/sh\nPROCS=disabledsvc\n",0o644);
        write("rc.func","#!/bin/sh\n",0o755);
        let services=discover_services_in(dir.to_str().unwrap(),"entware");
        let ids:Vec<_>=services.iter().map(|s|s.id.as_str()).collect();
        assert_eq!(ids,vec!["kmod_config","doqd","disabled","lighttpd"]);
        let doqd=services.iter().find(|s|s.id=="doqd").unwrap();
        assert_eq!(doqd.name,"DoQ");
        assert_eq!(doqd.desc,"DNS-over-QUIC forwarder");
        assert_eq!(doqd.category,"d2k_doq");
        assert!(doqd.enabled&&doqd.daemon&&doqd.protected&&!doqd.running);
        let lighttpd=services.iter().find(|s|s.id=="lighttpd").unwrap();
        assert_eq!(lighttpd.desc,"lighttpd","$PROCS must be expanded");
        assert!(!lighttpd.enabled,"ENABLED=no disables autostart");
        assert_eq!(lighttpd.category,"extra");
        let oneshot=services.iter().find(|s|s.id=="kmod_config").unwrap();
        assert!(!oneshot.daemon,"a script without PROCS is not a daemon");
        let disabled=services.iter().find(|s|s.id=="disabled").unwrap();
        assert!(!disabled.enabled,"a non-executable S* script is not started by rc.unslung");
        assert!(!disabled.protected);
        let _=fs::remove_dir_all(&dir);
    }
    #[test] fn service_script_fields_and_slugs(){
        let text="#!/bin/sh\n# comment PROCS=ignored\nENABLED = yes\nPROCS='doqd'\nDESC=\"quoted desc\"\n";
        assert_eq!(service_field(text,"PROCS").as_deref(),Some("doqd"));
        assert_eq!(service_field(text,"DESC").as_deref(),Some("quoted desc"));
        assert_eq!(service_field(text,"ENABLED").as_deref(),Some("yes"));
        assert_eq!(service_field(text,"MISSING"),None);
        assert_eq!(service_slug("S99cudy-monitor"),"cudy-monitor");
        assert_eq!(service_slug("S00kmod_config"),"kmod_config");
        assert_eq!(service_slug("K10foo"),"foo");
        assert_eq!(service_slug("S99"),"s99");
        assert_eq!(process_candidates(Some("a b".into()),"x"),vec!["a","b","x","xd"]);
        assert_eq!(process_candidates(None,"d2k"),vec!["d2kd","d2kc","d2ktg","d2kpanel","d2k"]);
        assert_eq!(process_candidates(Some("d2kd".into()),"d2k"),
            vec!["d2kd","d2kc","d2ktg","d2kpanel","d2k"]);
        assert_eq!(service_category("dropbear",""),"network");
        assert_eq!(service_category("cudy-monitor","Cudy Monitor Pro"),"system");
        assert_eq!(service_category("d2k",""),"d2k_doq");
        assert_eq!(service_category("unknown",""),"extra");
        assert!(service_protected("cudy-monitor")&&service_protected("dropbear")&&service_protected("doqd"));
        assert!(!service_protected("lighttpd"));
    }
    #[test] fn service_state_is_honest(){
        let make=|running:bool,enabled:bool,daemon:bool,status_known:bool|{
            ServiceInfo{id:"demo".into(),name:"demo".into(),desc:"demo".into(),
                category:"extra",manager:"entware",script:"/nonexistent/S99demo".into(),
                running,enabled,enabled_known:true,daemon,status_known,protected:false,pids:Vec::new()}
        };
        assert_eq!(service_state(&make(true,true,true,true)),"running");
        assert_eq!(service_state(&make(false,true,true,true)),"stopped");
        assert_eq!(service_state(&make(false,false,true,true)),"stopped");
        assert_eq!(service_state(&make(false,true,false,true)),"oneshot");
        assert_eq!(service_state(&make(false,true,true,false)),"unknown");
    }
    #[test] fn discovery_removal_unknown_and_native_openwrt(){
        let base=std::env::temp_dir().join(format!("monitor-discovery-fixtures-{}",std::process::id()));
        let _=fs::remove_dir_all(&base);
        let init=base.join("init");let proc=base.join("proc");let rc=base.join("rc");
        for d in [&init,&proc,&rc]{fs::create_dir_all(d).unwrap();}
        let write=|name:&str,text:&str|{
            let p=init.join(name);fs::write(&p,text).unwrap();
            fs::set_permissions(&p,fs::Permissions::from_mode(0o755)).unwrap();
        };
        let scan=|manager|discover_services_from(init.to_str().unwrap(),manager,proc.to_str().unwrap(),rc.to_str().unwrap());
        write("S99d2k","#!/bin/sh\nENABLED=yes\n");
        write("S99mystery","#!/bin/sh\nPROCS=$DYNAMIC\n");
        let s=scan("entware");
        assert_eq!(s.scan_status,"complete");
        assert_eq!(s.services.iter().map(|x|x.id.as_str()).collect::<Vec<_>>(),vec!["d2k","mystery"]);
        assert_eq!(service_state(&s.services[0]),"stopped");
        assert_eq!(service_state(&s.services[1]),"unknown");
        let json:serde_json::Value=serde_json::from_str(&service_rows_json(&s.services,&HashMap::new(),0.0)).unwrap();
        assert_eq!(json[0]["state"],"stopped");
        assert_eq!(json[1]["state"],"unknown");
        assert!(json[1]["processes"].is_null());
        let pid=proc.join("42");fs::create_dir(&pid).unwrap();
        fs::write(pid.join("comm"),"d2kd\n").unwrap();
        fs::write(pid.join("cmdline"),b"/opt/bin/d2kd\0").unwrap();
        assert_eq!(service_state(&scan("entware").services[0]),"running");
        fs::remove_dir_all(&proc).unwrap();
        assert_eq!(service_state(&scan("entware").services[0]),"unknown");
        fs::remove_file(init.join("S99d2k")).unwrap();
        assert!(scan("entware").services.iter().all(|x|x.id!="d2k"));
        fs::remove_file(init.join("S99mystery")).unwrap();
        fs::create_dir_all(&proc).unwrap();
        write("dnsmasq","#!/bin/sh /etc/rc.common\nSTART=19\n");
        write("native","#!/bin/sh /etc/rc.common\nSTART=21\n");
        write("helper","#!/bin/sh\n");
        std::os::unix::fs::symlink(init.join("dnsmasq"),rc.join("S19dnsmasq")).unwrap();
        let s=scan("openwrt");
        assert_eq!(s.services.iter().map(|x|x.id.as_str()).collect::<Vec<_>>(),vec!["dnsmasq","native"]);
        assert!(s.services[0].enabled);
        assert!(!s.services[1].enabled);
        assert_eq!(service_state(&s.services[0]),"stopped");
        assert_eq!(service_state(&s.services[1]),"unknown");
        fs::remove_dir_all(&init).unwrap();
        assert_eq!(scan("openwrt").scan_status,"unavailable");
        let _=fs::remove_dir_all(&base);
    }
    #[test] fn service_process_uptime_parser_is_fail_closed(){
        let mut fields=vec!["0";20];
        fields[0]="S";fields[19]="2500";
        let stat=format!("42 (doqd) {}",fields.join(" "));
        assert_eq!(service_pid_age(&stat,100.0),Some(75));
        assert_eq!(service_pid_age(&stat,10.0),None);
        assert_eq!(service_pid_age("malformed",100.0),None);
        assert_eq!(service_pid_age(&stat,f64::NAN),None);
        let empty:HashMap<u64,f64>=HashMap::new();
        assert_eq!(service_metrics(&[],&empty,100.0),(Some(0.0),Some(0.0),None));
        assert_eq!(service_metrics(&[u32::MAX],&empty,100.0),(None,None,None));
    }
    #[test] fn network_rates_normal_and_new_interface(){
        let old=Net{rx:1000,tx:2000};
        let current=Net{rx:2000,tx:2400};
        assert_eq!(network_rates(Some(&old),&current,2.0),(500.0,200.0,false));
        assert_eq!(network_rates(None,&current,2.0),(0.0,0.0,false));
    }
    #[test] fn network_rates_detects_reset_on_either_counter(){
        let old=Net{rx:1000,tx:2000};
        assert_eq!(network_rates(Some(&old),&Net{rx:50,tx:3000},2.0),(0.0,0.0,true));
        assert_eq!(network_rates(Some(&old),&Net{rx:3000,tx:50},2.0),(0.0,0.0,true));
        assert_eq!(network_rates(Some(&old),&Net{rx:0,tx:0},2.0),(0.0,0.0,true));
    }
    #[test] fn network_rates_counter_epoch_restart(){
        let before=Net{rx:1000000,tx:500000};
        let restarted=Net{rx:200,tx:50};
        let after=Net{rx:2600,tx:1050};
        assert!(network_rates(Some(&before),&restarted,2.0).2);
        assert_eq!(network_rates(Some(&restarted),&after,2.0),(1200.0,500.0,false));
    }
    #[test] fn network_history_includes_active_wan_among_many_interfaces(){
        let mut traffic=(0..32).map(|i|(format!("eth0.{}",i),5000.,5000.))
            .collect::<Vec<_>>();
        traffic.push(("eth2.30".to_owned(),12.,25.));
        let tracked=select_history_interfaces(traffic,Some("eth2.30"));
        assert_eq!(tracked.len(),16);
        assert_eq!(tracked[0].0,"eth2.30");
        assert!(tracked.iter().any(|(name,_,_)|name=="eth2.30"));
        let generic=(0..3).map(|i|(format!("eth0.{}",i),10.,20.)).collect();
        let all=select_history_interfaces(generic,None);
        assert_eq!(all.len(),3);
    }
    #[test] fn wan_main_route_prefers_lowest_metric(){
        let table="Iface Destination Gateway Flags RefCnt Use Metric Mask MTU Window IRTT\n\
br-lan 0002A8C0 00000000 0001 0 0 0 00FFFFFF 0 0 0\n\
eth2.4 00000000 0100000A 0003 0 0 100 00000000 0 0 0\n\
pppoe-wan 00000000 00000000 0001 0 0 10 00000000 0 0 0\n";
        assert_eq!(default_wan_from_routes(table),(Some("pppoe-wan".into()),"main_ipv4_route"));
    }
    #[test] fn wan_route_ambiguous_or_unavailable(){
        let header="Iface Destination Gateway Flags RefCnt Use Metric Mask MTU Window IRTT\n";
        assert_eq!(default_wan_from_routes(header),(None,"missing"));
        assert_eq!(default_wan_from_routes(&(header.to_owned()+
            "wan0 00000000 00000000 0001 0 0 10 00000000 0 0 0\n"+
            "wan1 00000000 00000000 0001 0 0 10 00000000 0 0 0\n")),(None,"ambiguous"));
        assert_eq!(default_wan_from_routes(&(header.to_owned()+
            "wan0 00000000 00000000 0000 0 0 1 00000000 0 0 0\n"+
            "wan1 00000000 00000000 0201 0 0 1 00000000 0 0 0\n")),(None,"missing"));
        assert_eq!(default_wan_from_routes(&(header.to_owned()+
            "wan0 00000000 00000000 0001 0 0 1 FFFFFFFF 0 0 0\n")),(None,"missing"));
        assert_eq!(default_wan_from_routes(&(header.to_owned()+
            "../unsafe 00000000 00000000 0001 0 0 1 00000000 0 0 0\n")),(None,"missing"));
    }
    #[test] fn diagnostic_redaction(){
        let x="client 192.168.1.1 connected; mac=AA:BB:CC:DD:EE:FF user@host";
        let safe=sanitize_diag(x);
        assert!(safe.contains("192.168.1.1"),"IPv4 addresses remain visible");
        assert!(safe.contains("AA:BB:CC:DD:EE:FF"),"MAC addresses remain visible");
        assert!(!safe.contains("user@host"),"Email addresses remain masked");
        assert!(sanitize_diag("login from 10.0.0.1:5588").contains("10.0.0.1"));
        assert!(sanitize_diag("client 2001:db8:85a3:0000:0000:8a2e:0370:7334").contains("2001:db8:85a3:0000:0000:8a2e:0370:7334"));
        assert!(sanitize_diag("ndm: client disconnected").contains("client disconnected"));
        assert_eq!(sanitize_diag("password=hello hidden"),"[строка со служебными данными скрыта]");
        assert!(sanitize_diag("service restarted").contains("service restarted"));
    }
    #[test] fn keenetic_terminal_wrapping_fixture(){
        let raw="\x1b[K\nI [Nov 11 13:54:00] ndm: 192.0.2.18 client disconnected.\n  /var/run/ndm.core.socket.\n\x1b[0mW [Nov 11 13:54:01] ndm: AA:BB:CC:DD:EE:FF joined.\n";
        let parsed=keenetic_log_events(raw);
        assert_eq!(parsed.len(),2,"terminal fragments must not be separate events");
        assert!(parsed[0].contains("client disconnected. /var/run/ndm.core.socket."));
        assert!(!parsed[0].contains("[K"));
        assert!(parsed[0].contains("192.0.2.18"));
        assert!(parsed[1].contains("AA:BB:CC:DD:EE:FF"));
        let safe=sanitize_diag(&parsed[0]);
        assert!(safe.contains("192.0.2.18"));
    }
    #[test] fn keenetic_truncated_and_empty_output_fixture(){
        assert!(keenetic_log_events("\x1b[K\n\n").is_empty());
        assert!(keenetic_log_events("some unrelated Entware data").is_empty());
        let one=keenetic_log_events("E [Nov 11 13:54:03] error\n  password=secret\n");
        assert_eq!(one.len(),1);
        assert_eq!(sanitize_diag(&one[0]),"[строка со служебными данными скрыта]");
    }
    #[test] fn keenetic_cli_session_noise_is_optional(){
        let disconnect="I [Nov 11 14:27:20] ndm: Core::Session: client disconnected.";
        let connected="I [Nov 11 14:27:20] ndm: Core::Server: started Session /var/run/ndm.core.socket.";
        let useful="I [Nov 11 14:27:21] ndm: Network::Interface: connection established.";
        let other="I [Nov 11 14:27:22] daemon: client disconnected.";
        assert!(is_ndmc_session_housekeeping(disconnect));
        assert!(is_ndmc_session_housekeeping(connected));
        assert!(!is_ndmc_session_housekeeping(useful));
        assert!(!is_ndmc_session_housekeeping(other));
        let events=[disconnect,connected,useful,other];
        assert_eq!(events.iter().filter(|e|!is_ndmc_session_housekeeping(e)).count(),2);
        assert_eq!(events.iter().filter(|_|true).count(),4);
    }
    #[test] fn ram_htop_vs_available_fixture(){
        let fixture="MemTotal: 239564 kB\nMemFree: 50632 kB\nMemAvailable: 73540 kB\nBuffers: 17960 kB\nCached: 51872 kB\nShmem: 3084 kB\nSReclaimable: 10868 kB\n";
        assert_eq!(htop_used_kib(fixture),Some(111316));
        assert_eq!(mem_kib(fixture,"MemAvailable:"),Some(73540));
        assert_eq!(mem_kib(fixture,"MemTotal:").unwrap()-mem_kib(fixture,"MemAvailable:").unwrap(),166024);
        assert_eq!(htop_used_kib("MemTotal: 239564 kB\n"),None);
    }
    #[test] fn ram_underflow_is_clamped(){
        let source="MemTotal: 100 kB\nMemFree: 90 kB\nBuffers: 40 kB\nCached: 40 kB\nSReclaimable: 40 kB\nShmem: 0 kB\n";
        assert_eq!(htop_used_kib(source),Some(0));
    }
    #[test] fn history_size(){let mut v=VecDeque::with_capacity(HISTORY_POINTS);for i in 0..3000 {if v.len()==HISTORY_POINTS{v.pop_front();}v.push_back(i)}assert_eq!(v.len(),1080);assert_eq!(v.front(),Some(&1920));}
    #[test] fn restart_identity(){assert!(service_restarted(&[12],&[13]));assert!(service_restarted(&[],&[13]));assert!(!service_restarted(&[12],&[12]));assert!(!service_restarted(&[12],&[]));assert!(!service_restarted(&[12,13],&[13,14]));}
    #[test] fn iface_validation(){assert!(valid_iface("br-lan"));assert!(valid_iface("pppoe-wan"));assert!(valid_iface("wlan0"));assert!(valid_iface("eth0.2"));assert!(!valid_iface("../etc/passwd"));assert!(!valid_iface("bad?iface"));assert!(!valid_iface(""));}
    #[test] fn telemetry_counter_validity(){
        let read=|s|cpu_from(s).0.unwrap();
        let old=read("cpu 10 0 0 90 0 0 0 0 0 0");
        let zero=read("cpu 10 0 0 190 0 0 0 0 0 0");
        assert_eq!(measured_cpu(Some(&old),Some(&zero)),(Some(0.0),"ok"));
        assert_eq!(measured_cpu(Some(&old),Some(&old)),(None,"warming"));
        assert_eq!(measured_cpu(Some(&zero),Some(&old)),(None,"invalid"));
        assert_eq!(measured_cpu(None,Some(&old)),(None,"warming"));
        assert_eq!(cpu_from("").1,"unavailable");
        assert_eq!(cpu_from("cpu 0 BAD 0 0").1,"invalid");
        assert_eq!(read("cpu 10 0 0 90 0 0 0 0 100 200").total,100);
        assert_eq!(sample_quality("ok",2),"ok");
        assert_eq!(sample_quality("ok",7),"stale");
        assert_eq!(json_number(Some(0.0)),"0.00");
        assert_eq!(json_number(None),"null");
    }
    #[test] fn telemetry_memory_and_disk_validity(){
        let zero=memory_from("MemTotal: 1048576 kB\nMemAvailable: 1048576 kB\nCached: 0 kB\n");
        assert_eq!((zero.used,zero.percent,zero.cached,zero.quality),(Some(0),Some(0.0),Some(0),"ok"));
        let missing=memory_from("MemTotal: 1048576 kB\n");
        assert_eq!((missing.used,missing.percent,missing.quality),(None,None,"unavailable"));
        let invalid=memory_from("MemTotal: 1048576 kB\nMemAvailable: 2048576 kB\n");
        assert_eq!((invalid.used,invalid.percent,invalid.quality),(None,None,"invalid"));
        assert_eq!(memory_from("").quality,"unavailable");
        let disk=disk_from("fs 10240 0 10240 0% /","/opt");
        assert_eq!((disk.total,disk.used,disk.quality,disk.percent),(Some(10),Some(0),"ok",Some(0.0)));
        assert_eq!(disk_from("fs 10240 bad 0 100% /","/opt").quality,"invalid");
        assert_eq!(disk_from("","/opt").quality,"unavailable");
    }
    #[test] fn telemetry_sensor_fixture(){
        let base=std::env::temp_dir().join(format!("monitor-sensors-{}",std::process::id()));
        let _=fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let thermal=base.join("thermal");let hwmon=base.join("hwmon");
        let scan=||scan_sysfs_temps(thermal.to_str().unwrap(),hwmon.to_str().unwrap());
        let (none,rejected)=scan();
        assert_eq!(temperature_quality(&none,rejected),"unavailable");
        let zone=thermal.join("thermal_zone0");
        fs::create_dir_all(&zone).unwrap();
        fs::write(zone.join("type"),"cpu").unwrap();
        fs::write(zone.join("temp"),"garbage").unwrap();
        let (none,rejected)=scan();assert_eq!(temperature_quality(&none,rejected),"invalid");
        fs::write(zone.join("temp"),"66000").unwrap();
        let wifi=thermal.join("thermal_zone1");fs::create_dir_all(&wifi).unwrap();
        fs::write(wifi.join("type"),"wifi").unwrap();fs::write(wifi.join("temp"),"49000").unwrap();
        let (both,rejected)=scan();assert_eq!(temperature_quality(&both,rejected),"ok");
        assert_eq!(sensor_roles(&both),(Some(66.0),Some(49.0)));
        fs::write(wifi.join("temp"),"0").unwrap();
        let (cpu,rejected)=scan();assert_eq!(temperature_quality(&cpu,rejected),"partial");
        assert_eq!(sensor_roles(&cpu),(Some(66.0),None));
        let _=fs::remove_dir_all(&base);
    }
    #[test] fn netis_n6_hwmon_fixture_and_aliases(){
        use std::os::unix::fs::symlink;
        let root=std::env::temp_dir().join(format!("monitor-netis-hwmon-{}",std::process::id()));
        fs::create_dir(&root).unwrap();
        let thermal=root.join("thermal");let hwmon=root.join("hwmon");
        let scan=||scan_sysfs_temps(thermal.to_str().unwrap(),hwmon.to_str().unwrap());
        assert_eq!(scan(),(Vec::new(),0));
        // Reverse creation order, matching issue #150's equal values. Generic names
        // do not establish physical identity or CPU/Wi-Fi role.
        for id in ["hwmon1","hwmon0"]{
            let dir=hwmon.join(id);fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("name"),"mt76\n").unwrap();
            fs::write(dir.join("temp1_label"),"temperature\n").unwrap();
            fs::write(dir.join("temp1_input"),"47000\n").unwrap();
            fs::write(dir.join("temp_input"),"31000").unwrap();
            fs::write(dir.join("temp1_max"),"99999").unwrap();
        }
        let (both,rejected)=scan();
        assert_eq!(both,vec![("hwmon:mt76:temperature [hwmon0:temp1]".into(),47.0),
                            ("hwmon:mt76:temperature [hwmon1:temp1]".into(),47.0)]);
        assert_eq!(temperature_quality(&both,rejected),"ok");
        assert_eq!(sensor_roles(&both),(None,None));
        // Later #150 tester evidence confirms both mt7915 PHY names as Wi-Fi;
        // the two channels still do not establish two independent physical dies.
        for (index,id) in ["hwmon0","hwmon1"].iter().enumerate(){
            fs::write(hwmon.join(*id).join("name"),format!("mt7915_phy{index}\n")).unwrap();
        }
        let (reported,rejected)=scan();
        assert_eq!(reported,vec![("hwmon:mt7915_phy0:temperature [hwmon0:temp1]".into(),47.0),
                                ("hwmon:mt7915_phy1:temperature [hwmon1:temp1]".into(),47.0)]);
        assert_eq!(sensor_roles(&reported),(None,Some(47.0)));assert_eq!(rejected,0);
        // Missing optional metadata is valid; never infer role from an index.
        for id in ["hwmon0","hwmon1"]{
            let dir=hwmon.join(id);
            fs::remove_file(dir.join("name")).unwrap();
            fs::remove_file(dir.join("temp1_label")).unwrap();
        }
        let (anonymous,rejected)=scan();
        assert_eq!(anonymous,vec![("hwmon:hwmon0:temp1 [hwmon0:temp1]".into(),47.0),
                                 ("hwmon:hwmon1:temp1 [hwmon1:temp1]".into(),47.0)]);
        assert_eq!(sensor_roles(&anonymous),(None,None));assert_eq!(rejected,0);
        let first=hwmon.join("hwmon0/temp1_input");let second=hwmon.join("hwmon1/temp1_input");
        fs::remove_file(&second).unwrap();symlink(&first,&second).unwrap();
        assert_eq!(scan(),(vec![anonymous[0].clone()],0));
        // A thermal alias of that same canonical file wins deterministically.
        let zone=thermal.join("thermal_zone0");fs::create_dir_all(&zone).unwrap();
        fs::write(zone.join("type"),"cpu-thermal\n").unwrap();
        symlink(&first,zone.join("temp")).unwrap();
        let (one,rejected)=scan();
        assert_eq!(one,vec![("thermal:cpu-thermal".into(),47.0)]);
        assert_eq!(sensor_roles(&one),(Some(47.0),None));assert_eq!(rejected,0);
        // An unreadable known input (a directory) must not disappear as 'no sensor'.
        // Deterministic even if tests are run as root, unlike chmod-based fixtures.
        fs::remove_file(&second).unwrap();fs::create_dir(&second).unwrap();
        let (one,rejected)=scan();assert_eq!(one.len(),1);
        assert_eq!(temperature_quality(&one,rejected),"partial");
        for raw in ["","bad","0","151000","-47000"]{
            fs::write(&first,raw).unwrap();let (none,rejected)=scan();
            assert!(none.is_empty());assert_eq!(temperature_quality(&none,rejected),"invalid");
        }
        // Genuine independent thermal fallback with hwmon unavailable.
        fs::remove_dir_all(&hwmon).unwrap();fs::remove_file(zone.join("temp")).unwrap();
        fs::write(zone.join("temp"),"66000").unwrap();
        let (fallback,rejected)=scan();
        assert_eq!(sensor_roles(&fallback),(Some(66.0),None));
        assert_eq!(temperature_quality(&fallback,rejected),"ok");
        fs::remove_dir_all(&thermal).unwrap();assert_eq!(scan(),(Vec::new(),0));
        fs::remove_dir_all(&root).unwrap();
    }
    #[test] fn cpu_math(){assert_eq!(cpu_percent(0,0),0.0);assert_eq!(cpu_percent(100,20),80.0);assert_eq!(cpu_percent(10,100),0.0);}
    #[test] fn json_quote(){assert_eq!(quoted("a\"b"),"\"a\\\"b\"");assert_eq!(quoted("test\n"),"\"test\\n\"");}
    #[test] fn token_match(){assert!(constant_time_match(b"abc",b"abc"));assert!(!constant_time_match(b"abc",b"abd"));assert!(!constant_time_match(b"abc",b"abc0"));}
    #[test] fn authorization_marker_lifecycle_and_fail_closed(){
        let dir=std::env::temp_dir().join(format!("cudy-auth-unit-{}",std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path=dir.join("access-token");let path=path.to_str().unwrap();
        assert!(matches!(auth_state_at(path),AuthState::Disabled));
        let key=create_auth_token_at(path).unwrap();
        assert_eq!(key.len(),64);
        assert!(matches!(auth_state_at(path),AuthState::Enabled(ref v) if v==&key));
        assert_eq!(fs::metadata(path).unwrap().permissions().mode()&0o777,0o600);
        for invalid in [b"".as_slice(),b"wrong",b"\xff", &[b'a';67]]{
            fs::write(path,invalid).unwrap();
            assert!(matches!(auth_state_at(path),AuthState::Invalid));
        }
        fs::write(path,key.as_bytes()).unwrap();
        fs::set_permissions(path,fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(auth_state_at(path),AuthState::Invalid));
        fs::set_permissions(path,fs::Permissions::from_mode(0o000)).unwrap();
        assert!(matches!(auth_state_at(path),AuthState::Invalid));
        fs::remove_file(path).unwrap();
        assert!(matches!(auth_state_at(path),AuthState::Invalid));
        std::os::unix::fs::symlink(dir.join("missing"),path).unwrap();
        assert!(matches!(auth_state_at(path),AuthState::Invalid));
        fs::remove_file(path).unwrap();
        fs::create_dir(path).unwrap();
        assert!(matches!(auth_state_at(path),AuthState::Invalid));
        fs::remove_dir(path).unwrap();
        create_auth_token_at(path).unwrap();
        disable_auth_at(path).unwrap();
        assert!(matches!(auth_state_at(path),AuthState::Disabled));
        // Legacy keys are accepted and can receive durable markers.
        let mut f=fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(path).unwrap();
        f.write_all(key.as_bytes()).unwrap();drop(f);
        assert!(matches!(auth_state_at(path),AuthState::Enabled(_)));
        ensure_auth_marker(path).unwrap();fs::remove_file(path).unwrap();
        assert!(matches!(auth_state_at(path),AuthState::Invalid));
        fs::remove_file(auth_marker(path)).unwrap();fs::remove_dir(dir).unwrap();
    }
    #[test] fn duplicate_credential_header_is_rejected(){
        let valid="GET /api/status HTTP/1.1\r\nX-Monitor-Token: fixture-token\r\n\r\n";
        assert!(authorized(valid,"fixture-token"));
        assert!(!authorized(&valid.replace("\r\n\r\n","\r\nx-monitor-token: fixture-token\r\n\r\n"),"fixture-token"));
    }
    #[test] fn semver_update_detection(){
        assert_eq!(update_available("1.0.3","1.0.2"),Some(true));
        assert_eq!(update_available("1.0.3","1.0.3"),Some(false));
        assert_eq!(update_available("1.0.2","1.0.3"),Some(false));
        assert_eq!(update_available("1.10.0","1.9.9"),Some(true));
        assert_eq!(update_available("2.0.0","1.99.99"),Some(true));
        assert_eq!(update_available("1.0.0","2.0.0"),Some(false));
        for invalid in ["unknown","1.0","1.0.3-beta","1..2","1.2.3.4","","1.2.x"] {
            assert_eq!(update_available(invalid,"1.0.0"),None);
            assert_eq!(update_available("1.0.3",invalid),None);
        }
    }
    #[test] fn update_origin_accepts_local_page_and_rejects_other_sites(){
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let address=listener.local_addr().unwrap();
        let peer=TcpStream::connect(address).unwrap();
        let (server,_)=listener.accept().unwrap();
        let host=address.to_string();
        let base=format!("POST /api/update/apply HTTP/1.1\r\nHost: {host}\r\nX-Monitor-Action: apply\r\nX-Monitor-Page-Origin: http://{host}\r\n\r\n");
        assert!(same_origin(&base,&server,"apply"));
        let traditional=format!("POST /api/update/apply HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\nX-Monitor-Action: apply\r\n\r\n");
        assert!(same_origin(&traditional,&server,"apply"));
        assert!(!same_origin(&traditional.replace("\r\n\r\n",&format!("\r\nHost: {host}\r\n\r\n")),&server,"apply"));
        assert!(!same_origin(&traditional.replace("\r\n\r\n",&format!("\r\nOrigin: http://{host}\r\n\r\n")),&server,"apply"));
        assert!(!same_origin(&traditional.replace("\r\n\r\n","\r\nSec-Fetch-Site: cross-site\r\n\r\n"),&server,"apply"));
        assert!(!same_origin(&base.replace("X-Monitor-Action: apply","X-Monitor-Action: auth-enable"),&server,"apply"));
        assert!(!same_origin(&base.replace(&format!("http://{host}"),"http://evil.invalid"),&server,"apply"));
        assert!(!same_origin(&base.replace("\r\n\r\n","\r\nOrigin: http://evil.invalid\r\n\r\n"),&server,"apply"));
        assert!(!same_origin(&base.replace("\r\n\r\n","\r\nSec-Fetch-Site: cross-site\r\n\r\n"),&server,"apply"));
        drop(peer);
    }
    #[test] fn same_origin_fallback_requires_first_party_header(){
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=listener.local_addr().unwrap();
        let client=TcpStream::connect(addr).unwrap();
        let (server,_)=listener.accept().unwrap();
        let host=addr.to_string();
        let valid=format!("POST /api/auth/enable HTTP/1.1\r\nHost: {host}\r\nX-Monitor-Action: auth-enable\r\nX-Monitor-Page-Origin: http://{host}\r\n\r\n");
        assert!(same_origin(&valid,&server,"auth-enable"));
        assert!(!same_origin(&valid.replace(&format!("X-Monitor-Page-Origin: http://{host}\r\n"),""),&server,"auth-enable"));
        assert!(!same_origin(&valid.replace(&format!("http://{host}"),"http://evil.invalid"),&server,"auth-enable"));
        assert!(!same_origin(&valid.replace("X-Monitor-Action: auth-enable","X-Monitor-Action: auth-disable"),&server,"auth-enable"));
        let malicious=format!("Origin: http://evil.invalid\r\n");
        assert!(!same_origin(&valid.replace("\r\n\r\n",&format!("\r\n{malicious}\r\n")),&server,"auth-enable"));
        assert!(!same_origin(&valid.replace("\r\n\r\n","\r\nSec-Fetch-Site: cross-site\r\n\r\n"),&server,"auth-enable"));
        let official=format!("POST /api/auth/enable HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\nX-Monitor-Action: auth-enable\r\n\r\n");
        assert!(same_origin(&official,&server,"auth-enable"));
        drop(client);
    }
    #[test] fn split_http_headers(){
        use std::net::TcpListener;
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=listener.local_addr().unwrap();
        let sender=std::thread::spawn(move||{
            let mut c=TcpStream::connect(addr).unwrap();
            c.write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n").unwrap();
            std::thread::sleep(Duration::from_millis(25));
            c.write_all(b"Origin: http://127.0.0.1\r\n\r\n").unwrap();
        });
        let (mut stream,_)=listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let headers=read_headers(&mut stream).unwrap().unwrap();
        assert!(headers.contains("Host: 127.0.0.1"));
        assert!(headers.ends_with("\r\n\r\n"));
        sender.join().unwrap();
    }
    #[test] fn reject_too_large_or_incomplete_headers(){
        use std::net::TcpListener;
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=listener.local_addr().unwrap();
        let sender=std::thread::spawn(move||{
            let mut c=TcpStream::connect(addr).unwrap();
            c.write_all(&vec![b'x';9000]).unwrap();
        });
        let (mut stream,_)=listener.accept().unwrap();
        assert_eq!(read_headers(&mut stream).unwrap_err().kind(),std::io::ErrorKind::InvalidData);
        sender.join().unwrap();
    }
}
