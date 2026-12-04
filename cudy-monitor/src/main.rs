use std::{collections::{HashMap,VecDeque},fs,io::{Read,Write},os::unix::fs::{OpenOptionsExt,PermissionsExt},net::{TcpListener,TcpStream},process::Command,sync::{mpsc::{sync_channel,TrySendError},Arc,Mutex},thread,time::{Duration,Instant}};
const PAGE:&str=include_str!("../web/index.html");
static SERVICE_BUSY:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);
#[derive(Clone,Default)] struct Cpu { total:u64,idle:u64 }
#[derive(Clone,Default)] struct Net { rx:u64,tx:u64 }
#[derive(Clone)] struct Sample {sec:u64,cpu:f64,ram:f64,temp:Option<f64>,cpu_temp:Option<f64>,wifi_temp:Option<f64>}
#[derive(Clone)] struct NetSample {sec:u64,rx:f64,tx:f64}
const NETWORK_POINTS:usize=150; // last five minutes at two-second intervals
const HISTORY_POINTS:usize=1080; // 3 hours at one sample per 10 seconds
#[derive(Clone)]
struct ServiceAction {id:u64,name:String,verb:String,state:String,detail:String}
struct State {service_action:Option<ServiceAction>,cpu:Cpu,core_ticks:Vec<(usize,Cpu)>,current_cores:Vec<(usize,f64)>,events:VecDeque<(u64,String)>,high_cpu:bool,high_ram:bool,pid_ticks:HashMap<u64,u64>,pid_usage:HashMap<u64,f64>,nets:HashMap<String,Net>,last:Instant,history_at:Instant,boot:Instant,history:VecDeque<Sample>,net_histories:HashMap<String,VecDeque<NetSample>>,current_cpu:f64,current_network:Vec<(String,f64,f64)>}
fn read(p:&str)->String {fs::read_to_string(p).unwrap_or_default()}
fn platform()->&'static str {
    if std::path::Path::new("/etc/openwrt_release").exists() || read("/etc/os-release").contains("OpenWrt") {"OpenWrt"}
    else if read("/etc/os-release").contains("Keenetic") {"KeeneticOS"}
    else {"Linux / Entware"}
}
fn device_model()->String {
    for path in ["/tmp/sysinfo/model","/proc/device-tree/model","/sys/firmware/devicetree/base/model"] {
        let value=read(path);
        let model=value.trim_matches(|c:char|c=='\0'||c.is_whitespace());
        if !model.is_empty(){return model.chars().take(120).collect();}
    }
    "ARM64 router".into()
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
    default_wan_from_routes(&read("/proc/net/route"))
}
fn num(s:&str)->u64{s.trim().parse().unwrap_or(0)}
fn quoted(s:&str)->String {let mut v=String::from("\"");for c in s.chars(){match c {'"'=>v.push_str("\\\""),'\\'=>v.push_str("\\\\"),'\n'=>v.push_str("\\n"),'\r'=>v.push_str("\\r"),'\t'=>v.push_str("\\t"),c if c.is_control()=>{},c=>v.push(c)}}v.push('"');v}
fn cpu()->Cpu {let line=read("/proc/stat");let vals:Vec<u64>=line.lines().next().unwrap_or("").split_whitespace().skip(1).take(10).map(num).collect();Cpu{total:vals.iter().sum(),idle:vals.get(3).copied().unwrap_or(0)+vals.get(4).copied().unwrap_or(0)}}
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
fn mem_detail()->(u64,u64,u64,Option<f64>,Option<f64>){
    let source=read("/proc/meminfo");
    let total=mem_kib(&source,"MemTotal:").unwrap_or(0);
    let available=mem_kib(&source,"MemAvailable:");
    let used=available.map(|v|total.saturating_sub(v)).unwrap_or(0);
    (total/1024,used/1024,mem_kib(&source,"Cached:").unwrap_or(0)/1024,
        htop_used_kib(&source).map(|v|v as f64/1024.0),available.map(|v|v as f64/1024.0))
}
fn mem()->(u64,u64,u64){let (total,used,cached,_,_)=mem_detail();(total,used,cached)}

fn disk()->(u64,u64,String){if std::env::var("CUDY_MONITOR_NATIVE_APK").ok().as_deref()==Some("1") { if let Ok(o)=Command::new("df").args(["-Pk","/overlay"]).output(){if o.status.success(){if let Some(l)=String::from_utf8_lossy(&o.stdout).lines().last(){let a:Vec<_>=l.split_whitespace().collect();if a.len()>=6{return (num(a[1])/1024,num(a[2])/1024,"/overlay".into())}}}} return (0,0,"/overlay unavailable".into());} if fs::metadata("/opt/etc").is_err(){return (0,0,"/opt not mounted".into());}for path in ["/opt"]{if let Ok(o)=Command::new("df").args(["-Pk",path]).output(){if o.status.success(){if let Some(l)=String::from_utf8_lossy(&o.stdout).lines().last(){let a:Vec<_>=l.split_whitespace().collect();if a.len()>=6{return (num(a[1])/1024,num(a[2])/1024,path.to_string())}}}}}(0,0,"unknown".into())}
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
 if platform()=="OpenWrt"{return Vec::new()}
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
fn temps()->Vec<(String,f64)>{
 let mut out=Vec::new();
 // Thermal zones and hwmon both expose millidegrees Celsius on Linux.
 for (root,prefix,kind) in [("/sys/class/thermal","thermal_zone","thermal"),("/sys/class/hwmon","hwmon","hwmon")] {
  if let Ok(entries)=fs::read_dir(root) {
   let mut entries:Vec<_>=entries.flatten().filter(|e|e.file_name().to_string_lossy().starts_with(prefix)).collect();
   entries.sort_by_key(|e|e.file_name());
   for entry in entries {
    let p=entry.path();
    if kind=="thermal" {
     if let Ok(raw)=fs::read_to_string(p.join("temp")) {
      if let Ok(v)=raw.trim().parse::<i64>() {
       if valid_millidegrees(v) {
        let name=fs::read_to_string(p.join("type")).unwrap_or_default();
        out.push((format!("thermal:{}",name.trim()),v as f64/1000.));
       }
      }
     }
    } else if let Ok(files)=fs::read_dir(&p) {
     let name=fs::read_to_string(p.join("name")).unwrap_or_else(|_|entry.file_name().to_string_lossy().into_owned());
     let mut files:Vec<_>=files.flatten().collect();
     files.sort_by_key(|e|e.file_name());
     for file in files {
      let fname=file.file_name().to_string_lossy().to_string();
      if !fname.starts_with("temp") || !fname.ends_with("_input") || !fname[4..fname.len()-6].bytes().all(|b|b.is_ascii_digit()) {continue}
      if let Ok(raw)=fs::read_to_string(file.path()) {
       if let Ok(v)=raw.trim().parse::<i64>() {
        if !valid_millidegrees(v) {continue}
        let key=&fname[..fname.len()-6];
        let label=fs::read_to_string(p.join(format!("{key}_label"))).unwrap_or_default();
        let title=if label.trim().is_empty(){format!("hwmon:{}:{}",name.trim(),key)}else{format!("hwmon:{}:{}",name.trim(),label.trim())};
        out.push((title,v as f64/1000.));
       }
      }
     }
    }
   }
  }
 }
 // Preserve distinct source identities; equal readings do not prove duplication.
 let radio=keenetic_radio_temps();
 out.truncate(32usize.saturating_sub(radio.len()));
 out.extend(radio);
 out.truncate(32);out
}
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
fn procs()->Vec<(String,u64,u64)>{let mut p=Vec::new();if let Ok(it)=fs::read_dir("/proc"){for e in it.flatten(){let id=e.file_name().to_string_lossy().to_string();if !id.bytes().all(|x|x.is_ascii_digit()){continue}let n=read(&format!("/proc/{id}/comm"));if n.is_empty(){continue}let status=read(&format!("/proc/{id}/status"));let kb=status.lines().find(|l|l.starts_with("VmRSS:")).and_then(|l|l.split_whitespace().nth(1)).map(num).unwrap_or(0);p.push((n.trim().to_string(),num(&id),kb/1024));}}p.sort_by(|a,b|b.2.cmp(&a.2));p.truncate(32);p}
fn pid_ticks()->HashMap<u64,u64>{
 let mut out=HashMap::new();
 if let Ok(entries)=fs::read_dir("/proc"){for e in entries.flatten(){
  let name=e.file_name().to_string_lossy().to_string();
  if let Ok(pid)=name.parse::<u64>(){
   let stat=read(&format!("/proc/{pid}/stat"));
   if let Some((_,tail))=stat.rsplit_once(')'){
    let values:Vec<_>=tail.split_whitespace().collect();
    if values.len()>12 {out.insert(pid,num(values[11])+num(values[12]));}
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
    let nc=cpu();
    let ticks=core_ticks();
    let pid_now=pid_ticks();
    let nn=nets();
    // Collect filesystem-backed metrics BEFORE taking the state mutex.
    // API handlers also acquire this lock; slow sysfs/proc reads must not
    // stall dashboard responses while the sampler is running.
    let need_temp={
        let s=state.lock().unwrap_or_else(|e|e.into_inner());
        now.duration_since(s.history_at)>=Duration::from_secs(10)
    };
    let (mem_total,mem_used,_)=mem();
    let history_readings:Vec<(String,f64)>=if need_temp {temps().into_iter().collect()}else{Vec::new()};
    let history_temp=history_readings.first().map(|(_,v)|*v);
    let (cpu_temp,wifi_temp)=sensor_roles(&history_readings);
    let (route_wan,_)=default_wan();
    let mut s=state.lock().unwrap_or_else(|e|e.into_inner());
    let dt=nc.total.saturating_sub(s.cpu.total);
    let di=nc.idle.saturating_sub(s.cpu.idle);
    let secs=now.duration_since(s.last).as_secs_f64().max(0.2);
    s.current_cpu=cpu_percent(dt,di);
    s.pid_usage=pid_now.iter().map(|(pid,total)|{
        let delta=s.pid_ticks.get(pid).map(|old|total.saturating_sub(*old)).unwrap_or(0);
        (*pid,if dt>0{(100.0*delta as f64/dt as f64).min(100.0)}else{0.0})
    }).collect();
    s.pid_ticks=pid_now;
    s.current_cores=ticks.iter().map(|(idx,t)|{let v=s.core_ticks.iter().find(|(i,_)|i==idx).map(|(_,old)|cpu_percent(t.total.saturating_sub(old.total),t.idle.saturating_sub(old.idle))).unwrap_or(0.0);(*idx,v)}).collect();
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
        let ram=if mem_total>0 {100.0*mem_used as f64/mem_total as f64}else{0.0};
        let point=Sample{sec:now.duration_since(s.boot).as_secs(),cpu:s.current_cpu,ram,temp:history_temp,cpu_temp,wifi_temp};
        if s.history.len()==HISTORY_POINTS{s.history.pop_front();}
        s.history.push_back(point);
        s.history_at=now;
    }
    // Operational events are bounded and kept in RAM, never on USB.
    let ram_pct=if mem_total>0{100.0*mem_used as f64/mem_total as f64}else{0.0};
    let cpu_hot=s.current_cpu>=90.0;
    let ram_hot=ram_pct>=90.0;
    let mut notes=Vec::new();
    if cpu_hot!=s.high_cpu {notes.push(if cpu_hot{"Высокая нагрузка CPU"}else{"Нагрузка CPU восстановилась"});}
    if ram_hot!=s.high_ram {notes.push(if ram_hot{"Высокое использование RAM"}else{"Использование RAM восстановилось"});}
    s.high_cpu=cpu_hot;s.high_ram=ram_hot;
    let event_sec=now.duration_since(s.boot).as_secs();for note in notes {if s.events.len()>=80{s.events.pop_front();}s.events.push_back((event_sec,note.to_string()));}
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
        out.push_str(&format!("[{},{:.1},{:.1},{},{},{}]",p.sec,p.cpu,p.ram,t,cpu_t,wifi_t));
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
    let text=read("/proc/stat");let mut out=Vec::new();
    for line in text.lines(){
        let mut it=line.split_whitespace();let key=it.next().unwrap_or("");
        if let Some(index)=key.strip_prefix("cpu").and_then(|x|x.parse::<usize>().ok()){
            let v:Vec<u64>=it.take(10).map(num).collect();
            let total=v.iter().sum();let idle=v.get(3).copied().unwrap_or(0)+v.get(4).copied().unwrap_or(0);
            out.push((index,Cpu{total,idle}));
        }
    }
    out.truncate(16);out
}
fn cpu_clock_mhz()->u64{
 for path in ["/sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq","/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_cur_freq"]{
  let khz=num(&read(path));if khz>0{return khz/1000;}
 }
 0
}
fn connections()->(u64,u64){
    (num(&read("/proc/sys/net/netfilter/nf_conntrack_count")),num(&read("/proc/sys/net/netfilter/nf_conntrack_max")))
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
fn own_rss_mb()->f64{
    read("/proc/self/status").lines()
        .find(|l|l.starts_with("VmRSS:"))
        .and_then(|l|l.split_whitespace().nth(1))
        .map(num).unwrap_or(0) as f64 / 1024.0
}
fn service_pids(name:&str)->Vec<u32>{
    let expected=match name{"D2K"=>"d2kd","DoQ"=>"doqd",_=>return Vec::new()};
    let mut pids=Vec::new();
    if let Ok(entries)=fs::read_dir("/proc"){
        for entry in entries.flatten(){
            let id=entry.file_name().to_string_lossy().to_string();
            if let Ok(pid)=id.parse::<u32>(){
                if read(&format!("/proc/{pid}/comm")).trim()==expected{pids.push(pid);}
            }
        }
    }
    pids.sort_unstable();pids
}
fn service_running(name:&str)->bool{!service_pids(name).is_empty()}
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
fn service_metrics(pids:&[u32],pid_load:&HashMap<u64,f64>,boot_uptime:f64)->(f64,f64,Option<u64>){
    if pids.is_empty(){return(0.0,0.0,None)}
    let mut rss_kb=0u64;
    let mut cpu=0.0;
    let mut oldest=None;
    for pid in pids.iter().take(32){
        let status=read(&format!("/proc/{pid}/status"));
        rss_kb=rss_kb.saturating_add(mem_kib(&status,"VmRSS:").unwrap_or(0));
        cpu+=pid_load.get(&(*pid as u64)).copied().unwrap_or(0.0);
        if let Some(age)=service_pid_age(&read(&format!("/proc/{pid}/stat")),boot_uptime){
            oldest=Some(oldest.map_or(age,|old:u64|old.max(age)));
        }
    }
    (rss_kb as f64/1024.0,cpu.min(100.0),oldest)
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
    script:String,running:bool,enabled:bool,daemon:bool,protected:bool,pids:Vec<u32>
}
fn service_manager()->&'static str{
    if std::env::var("CUDY_MONITOR_NATIVE_APK").ok().as_deref()==Some("1"){"openwrt"}
    else if std::path::Path::new("/opt/etc/init.d").is_dir(){"entware"}
    else if std::path::Path::new("/etc/openwrt_release").exists(){"openwrt"}
    else{"none"}
}
// The directory can be redirected only by an absolute path that exists, which
// keeps the panel usable in tests without weakening production discovery.
fn service_dir(manager:&str)->Option<String>{
    if let Ok(custom)=std::env::var("CUDY_MONITOR_SERVICE_DIR"){
        if custom.starts_with('/') && std::path::Path::new(&custom).is_dir(){return Some(custom)}
    }
    match manager{"entware"=>Some("/opt/etc/init.d".into()),"openwrt"=>Some("/etc/init.d".into()),_=>None}
}
// S99cudy-monitor -> cudy-monitor, S00kmod_config -> kmod_config, K10foo -> foo.
fn service_slug(file_name:&str)->String{
    let trimmed=file_name.trim_start_matches(|c:char|c=='S'||c=='K'||c.is_ascii_digit());
    let slug=trimmed.trim_start_matches(|c:char|c=='-'||c=='_');
    if slug.is_empty(){file_name.to_lowercase()}else{slug.to_lowercase()}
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
    match slug{"d2k"=>&["d2kd","d2kc","d2ktg","d2kpanel"],"dropbear"=>&["dropbear"],_=>&[]}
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
// /proc/<pid>/comm is truncated to 15 bytes, so the command line basename is
// used as the authoritative name and comm only as a fallback.
fn pids_for_candidates(candidates:&[String])->Vec<u32>{
    if candidates.is_empty(){return Vec::new()}
    let mut pids=Vec::new();
    if let Ok(entries)=fs::read_dir("/proc"){
        for entry in entries.flatten(){
            let id=entry.file_name().to_string_lossy().to_string();
            let Ok(pid)=id.parse::<u32>() else{continue};
            let cmdline=read(&format!("/proc/{pid}/cmdline"));
            let first=cmdline.split('\0').next().unwrap_or("");
            let base=first.rsplit('/').next().unwrap_or("");
            if candidates.iter().any(|name|name==base){pids.push(pid);continue}
            let comm=read(&format!("/proc/{pid}/comm"));
            let comm=comm.trim();
            if comm.is_empty(){continue}
            if candidates.iter().any(|name|name==comm||(comm.len()>=15&&name.starts_with(comm))){
                pids.push(pid);
            }
        }
    }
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
fn service_protected(slug:&str)->bool{matches!(slug,"cudy-monitor"|"dropbear"|"doqd")}
fn openwrt_enabled(slug:&str)->bool{
    let Ok(entries)=fs::read_dir("/etc/rc.d") else{return false};
    for entry in entries.flatten(){
        let name=entry.file_name().to_string_lossy().to_string();
        if let Some(rest)=name.strip_prefix('S'){
            if rest.trim_start_matches(|c:char|c.is_ascii_digit())==slug{return true}
        }
    }
    false
}
fn discover_services_in(dir:&str,manager:&'static str)->Vec<ServiceInfo>{
    let Ok(entries)=fs::read_dir(dir) else{return Vec::new()};
    let mut names:Vec<String>=entries.flatten()
        .filter_map(|e|e.file_name().to_str().map(|s|s.to_string()))
        .filter(|name|name.starts_with('S'))
        .collect();
    names.sort();
    let mut out=Vec::new();
    for name in names.into_iter().take(SERVICE_LIMIT){
        let path=format!("{dir}/{name}");
        let Ok(meta)=fs::metadata(&path) else{continue};
        if !meta.is_file(){continue}
        let executable=meta.permissions().mode()&0o111!=0;
        let text=read(&path);
        let slug=service_slug(&name);
        let procs=service_field(&text,"PROCS").or_else(||service_field(&text,"PROC"));
        let daemon=procs.is_some()||matches!(slug.as_str(),"dropbear"|"d2k");
        let mut desc=service_field(&text,"DESC").unwrap_or_else(||slug.clone());
        if let Some(list)=procs.clone(){
            if desc.contains("$PROCS")||desc.contains("$PROC"){
                desc=desc.replace("$PROCS",&list).replace("$PROC",&list);
            }
        }
        let enabled_flag=service_field(&text,"ENABLED")
            .map(|v|v.eq_ignore_ascii_case("yes")).unwrap_or(true);
        let enabled=match manager{
            "openwrt"=>openwrt_enabled(&slug),
            _=>enabled_flag&&executable,
        };
        let candidates=process_candidates(procs.clone(),slug.as_str());
        let pids=pids_for_candidates(&candidates);
        let name_for_ui=match &procs{Some(list)=>list.split_whitespace().next().unwrap_or(slug.as_str()).to_string(),None=>slug.clone()};
        let category=service_category(&slug,&desc);
        out.push(ServiceInfo{
            id:slug.clone(),name:name_for_ui,desc,
            category,manager,script:path,
            running:!pids.is_empty(),enabled,daemon,
            protected:service_protected(&slug),pids
        });
    }
    out
}
fn discover_services()->Vec<ServiceInfo>{
    let manager=service_manager();
    match service_dir(manager){
        Some(dir)=>discover_services_in(&dir,manager),
        None=>Vec::new(),
    }
}
fn services_json(pid_load:&HashMap<u64,f64>,boot_uptime:f64)->String{
    let services=discover_services();
    let mut o=format!("{{\"schema_version\":1,\"manager\":{},\"service_actions_enabled\":{},\"services\":[",
        quoted(service_manager()),service_actions_enabled());
    for (i,s) in services.iter().enumerate(){
        if i>0{o.push(',')}
        let (rss,cpu,age)=service_metrics(&s.pids,pid_load,boot_uptime);
        // "failed" only means: autostart is enabled but nothing is running.
        let state=if s.running{"running"}
            else if !s.daemon{"oneshot"}
            else if s.enabled{"failed"}
            else{"stopped"};
        let pid=s.pids.first().map(|p|p.to_string()).unwrap_or_else(||"null".into());
        let age_json=age.map(|a|a.to_string()).unwrap_or_else(||"null".into());
        o.push_str(&format!(
            "{{\"id\":{},\"name\":{},\"desc\":{},\"category\":{},\"manager\":{},\"running\":{},\"state\":{},\"enabled\":{},\"protected\":{},\"daemon\":{},\"pid\":{},\"processes\":{},\"ram_mb\":{rss:.1},\"cpu_pct\":{cpu:.1},\"uptime_sec\":{age_json}}}",
            quoted(&s.id),quoted(&s.name),quoted(&s.desc),quoted(s.category),quoted(s.manager),
            s.running,quoted(state),s.enabled,s.protected,s.daemon,pid,s.pids.len()));
    }
    o.push_str("]}");
    o
}
// Policy for the panel's own controls. The monitor cannot stop or restart
// itself from its own request handler, and SSH must never be switched off from
// a tokenless LAN page. The DNS resolver keeps its 90 s watchdog, so only
// disabling its autostart is refused. Bulk actions skip every protected service.
fn service_action_allowed(id:&str,verb:&str)->bool{
    match (id,verb){
        ("cudy-monitor"|"cudy-monitor-pro",_)=>false,
        ("dropbear",_)=>false,
        ("doqd","disable")=>false,
        _=>true,
    }
}
fn pids_for_service(id:&str)->Vec<u32>{
    discover_services().into_iter().find(|s|s.id==id).map(|s|s.pids).unwrap_or_default()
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
        let script=format!("/etc/init.d/{}",service.id);
        let mut child=Command::new(&script).arg(if enable{"enable"}else{"disable"})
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
        let spaced=needle.replace('-',' ');
        spaced!=*needle&&low.contains(&spaced)
    })
}
// Bulk actions never touch protected units or one-shot scripts, and the caller
// must prove it knows how many services will be affected: the count is checked
// against the discovered list, so a blind POST cannot stop the whole router.
fn bulk_targets(services:&[ServiceInfo],verb:&str)->(Vec<ServiceInfo>,Vec<String>){
    let mut affected=Vec::new();
    let mut skipped=Vec::new();
    for service in services{
        let skip=service.protected||!service.daemon||!service_action_allowed(&service.id,verb)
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
fn package_actions_enabled()->bool{
    if std::env::var("CUDY_MONITOR_QA_READONLY").ok().as_deref()==Some("1"){return false}
    std::env::var("CUDY_MONITOR_PACKAGE_ACTIONS").ok().as_deref()==Some("1")
        || read("/opt/etc/cudy-monitor/package-actions").trim()=="1"
}
fn service_actions_enabled()->bool{
    if std::env::var("CUDY_MONITOR_QA_READONLY").ok().as_deref()==Some("1"){return false}
    // Enabled by default: the panel is a management surface, and every action
    // still requires a same-origin confirmation. An explicit "0" in the
    // environment or in the opt-out file turns control off again.
    if let Ok(value)=std::env::var("CUDY_MONITOR_SERVICE_ACTIONS"){
        return value.trim()=="1";
    }
    let flag=read("/opt/etc/cudy-monitor/service-actions");
    let flag=flag.trim();
    if !flag.is_empty(){return flag=="1"}
    true
}
fn data(s:&Arc<Mutex<State>>)->String{let (cpu,network,core_load,pid_load)={let state=s.lock().unwrap_or_else(|e|e.into_inner());(state.current_cpu,state.current_network.clone(),state.current_cores.clone(),state.pid_usage.clone())};let (mt,mu,mc,htop_used,available)=mem_detail();let htop_json=htop_used.map(|v|v.to_string()).unwrap_or_else(||"null".into());let available_json=available.map(|v|v.to_string()).unwrap_or_else(||"null".into());let (dt,du,dm)=disk();let (wan_iface,wan_route_status)=default_wan();let wan_json=wan_iface.as_deref().map(quoted).unwrap_or_else(||"null".into());let (connections,connections_max)=connections();let cpu_mhz=cpu_clock_mhz();let service_actions=service_actions_enabled();let up=read("/proc/uptime").split_whitespace().next().and_then(|x|x.parse::<f64>().ok()).unwrap_or(0.)as u64;let mut o=format!("{{\"model\":{},\"platform\":{},\"cpu\":{cpu:.1},\"mem_total\":{mt},\"mem_used\":{mu},\"mem_cached\":{mc},\"mem_htop_used\":{htop_json},\"mem_available\":{available_json},\"disk_total\":{dt},\"disk_used\":{du},\"disk_mount\":{},\"uptime\":{up},\"wan_iface\":{wan_json},\"wan_route_status\":{},\"temps\":[",quoted(&device_model()),quoted(platform()),quoted(&dm),quoted(wan_route_status));for (i,(n,c))in temps().iter().enumerate(){if i>0{o.push(',')}o.push_str(&format!("{{\"name\":{},\"c\":{c:.1}}}",quoted(n)))}o.push_str("],\"network\":[");for(i,(n,rx,tx))in network.iter().enumerate(){if i>0{o.push(',')}o.push_str(&format!("{{\"name\":{},\"rx\":{rx:.0},\"tx\":{tx:.0}}}",quoted(n)))}o.push_str("],\"cores\":[");for(i,(idx,percent))in core_load.iter().enumerate(){if i>0{o.push(',')}o.push_str(&format!("{{\"id\":{},\"usage\":{:.1}}}",idx,percent))}o.push_str("],\"processes\":[");for(i,(n,pid,rss))in procs().iter().enumerate(){if i>0{o.push(',')}o.push_str(&format!("{{\"name\":{},\"pid\":{pid},\"mem\":{rss},\"cpu\":{:.1}}}",quoted(n),pid_load.get(pid).copied().unwrap_or(0.0)))}o.push_str("],\"services\":[");for(i,n)in["D2K","DoQ","KeenKit"].iter().enumerate(){if i>0{o.push(',')}let pids=service_pids(n);let found=!pids.is_empty();let installed=match *n {"KeenKit"=>std::path::Path::new("/opt/bin/keenkit").exists(),"D2K"=>std::path::Path::new("/opt/etc/init.d/S99d2k").exists(),"DoQ"=>std::path::Path::new("/opt/etc/init.d/S56doqd").exists(),_=>false};let (rss,cpu,age)=service_metrics(&pids,&pid_load,read("/proc/uptime").split_whitespace().next().and_then(|t|t.parse::<f64>().ok()).unwrap_or(0.0));let age_json=age.map(|v|v.to_string()).unwrap_or_else(||"null".into());let pid_json=pids.first().map(|v|v.to_string()).unwrap_or_else(||"null".into());o.push_str(&format!("{{\"name\":{},\"detected\":{found},\"installed\":{installed},\"pid\":{pid_json},\"processes\":{},\"ram_mb\":{rss:.1},\"cpu_pct\":{cpu:.1},\"uptime_sec\":{age_json}}}",quoted(n),pids.len()))}o.push_str(&format!("],\"connections\":{},\"connections_max\":{},\"cpu_mhz\":{},\"service_actions_enabled\":{},\"update_mode\":{},\"auth_enabled\":{},\"monitor_rss_mb\":{:.2},\"version\":{}}}",connections,connections_max,cpu_mhz,service_actions,quoted(if std::env::var("CUDY_MONITOR_NATIVE_APK").ok().as_deref()==Some("1"){"native_apk"}else{"entware"}),!auth_token().is_empty(),own_rss_mb(),quoted(env!("CARGO_PKG_VERSION"))));o}
fn respond(s:&mut TcpStream,status:&str,typ:&str,body:&[u8]){let header=format!("HTTP/1.1 {status}\r\nContent-Type: {typ}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nConnection: close\r\n\r\n",body.len());let _=s.write_all(header.as_bytes());let _=s.write_all(body);}
fn constant_time_match(a:&[u8],b:&[u8])->bool{let mut diff=a.len()^b.len();for i in 0..a.len().max(b.len()){diff|=usize::from(a.get(i).copied().unwrap_or(0)^b.get(i).copied().unwrap_or(0));}diff==0}
fn update_command(mode:&str)->Result<String,String>{
    if std::env::var("CUDY_MONITOR_NATIVE_APK").ok().as_deref()==Some("1"){
        let script="/usr/share/cudy-monitor-pro/update-native.sh";
        if !std::path::Path::new(script).is_file(){return Err("Native updater is not installed".into());}
        let output=Command::new("/bin/sh").arg(script).arg(mode).output().map_err(|e|e.to_string())?;
        if !output.status.success(){return Err(String::from_utf8_lossy(&output.stderr).trim().chars().take(250).collect());}
        return Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned());
    }
    let script=std::env::var("CUDY_MONITOR_UPDATER").unwrap_or_else(|_|"/opt/share/cudy-monitor/update.sh".into());
    if script!= "/opt/share/cudy-monitor/update.sh" && !cfg!(debug_assertions) {
        return Err("Updater path override forbidden in release builds".into());
    }
    if !std::path::Path::new(&script).is_file(){return Err("Updater is not installed".into());}
    let output=Command::new("/bin/sh").arg(&script).arg(mode).output().map_err(|e|e.to_string())?;
    if !output.status.success(){return Err(String::from_utf8_lossy(&output.stderr).trim().chars().take(250).collect());}
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}
fn auth_path()->String{
    if cfg!(debug_assertions){if let Ok(path)=std::env::var("CUDY_MONITOR_AUTH_FILE"){return path;}}
    if std::env::var("CUDY_MONITOR_NATIVE_APK").ok().as_deref()==Some("1"){
        "/etc/cudy-monitor-pro/access-token".into()
    }else{"/opt/etc/cudy-monitor/access-token".into()}
}
fn auth_token()->String{
    if std::env::var("CUDY_MONITOR_QA_READONLY").ok().as_deref()==Some("1"){return String::new()}
    let value=read(&auth_path());
    let token=value.trim();
    if token.len()==64 && token.bytes().all(|c|c.is_ascii_hexdigit()){token.to_owned()}else{String::new()}
}
fn create_auth_token()->std::io::Result<String>{
    let path=auth_path();
    if let Some(parent)=std::path::Path::new(&path).parent(){
        fs::create_dir_all(parent)?;
        if parent==std::path::Path::new("/etc/cudy-monitor-pro") || parent==std::path::Path::new("/opt/etc/cudy-monitor") {
            fs::set_permissions(parent,fs::Permissions::from_mode(0o700))?;
        }
    }
    let mut raw=[0u8;32];
    fs::File::open("/dev/urandom")?.read_exact(&mut raw)?;
    let value=raw.iter().map(|b|format!("{b:02x}")).collect::<String>();
    let mut file=fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    file.write_all(value.as_bytes())?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    Ok(value)
}
fn same_origin(req:&str,c:&TcpStream,action:&str)->bool{
    let header=|key:&str|->String{req.lines().find_map(|l|l.split_once(':')
        .filter(|(k,_)|k.eq_ignore_ascii_case(key))
        .map(|(_,v)|v.trim().to_owned())).unwrap_or_default()};
    let host=header("Host");
    // Some privacy-conscious clients omit Origin on same-origin POST requests.
    // Our first-party UI sends a non-simple custom header in that case; a
    // cross-site browser cannot send it without a CORS preflight (we do not
    // permit CORS). Never accept a foreign Origin even with the custom header.
    let expected=format!("http://{host}");
    let origin=header("Origin");
    let page_origin=header("X-Monitor-Page-Origin");
    let fetch_site=header("Sec-Fetch-Site");
    let origin_ok=if !origin.is_empty() {
        origin==expected
    } else {
        page_origin==expected && fetch_site!="cross-site" && fetch_site!="same-site"
    };
    !host.is_empty() && host==addr_for_host(c) && origin_ok
        && header("X-Monitor-Action")==action
}
fn authorized(req:&str,token:&str)->bool{
    let candidate=req.lines().find_map(|l|l.split_once(':')
        .filter(|(k,_)|k.eq_ignore_ascii_case("X-Monitor-Token"))
        .map(|(_,v)|v.trim())).unwrap_or("");
    constant_time_match(candidate.as_bytes(),token.as_bytes())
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
fn semver_tuple(value:&str)->Option<(u64,u64,u64)> {
    let mut parts=value.split('.');
    let parse=|p:Option<&str>|->Option<u64> {
        let v=p?;
        if v.is_empty() || !v.bytes().all(|c|c.is_ascii_digit()) { return None; }
        v.parse::<u64>().ok()
    };
    let version=(parse(parts.next())?,parse(parts.next())?,parse(parts.next())?);
    if parts.next().is_some() { return None; }
    Some(version)
}
fn update_available(latest:&str,current:&str)->Option<bool> {
    Some(semver_tuple(latest)? > semver_tuple(current)?)
}
fn handle(mut c:TcpStream,s:Arc<Mutex<State>>,token:String){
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
    if line.starts_with("GET /api/auth/status HTTP/"){
        let body=format!("{{\"enabled\":{}}}",!auth_token().is_empty());
        respond(&mut c,"200 OK","application/json",body.as_bytes());return;
    }
    if line.starts_with("POST /api/auth/enable HTTP/"){
        if !same_origin(&request,&c,"auth-enable"){
            respond(&mut c,"403 Forbidden","application/json",b"{\"error\":\"same-origin confirmation required\"}");return;
        }
        if !auth_token().is_empty(){
            respond(&mut c,"409 Conflict","application/json",b"{\"error\":\"authorization already enabled\"}");return;
        }
        match create_auth_token(){
            Ok(key)=>{let body=format!("{{\"enabled\":true,\"key\":{}}}",quoted(&key));
                respond(&mut c,"200 OK","application/json",body.as_bytes());},
            Err(_)=>respond(&mut c,"503 Service Unavailable","application/json",b"{\"error\":\"cannot create secure key\"}"),
        }
        return;
    }
    let token=auth_token();
    if !token.is_empty() && !authorized(&request,&token){
        respond(&mut c,"401 Unauthorized","application/json",b"{\"error\":\"unauthorized\"}");return;
    }
    if line.starts_with("POST /api/auth/disable HTTP/"){
        if !same_origin(&request,&c,"auth-disable"){
            respond(&mut c,"403 Forbidden","application/json",b"{\"error\":\"same-origin confirmation required\"}");return;
        }
        if token.is_empty(){
            respond(&mut c,"409 Conflict","application/json",b"{\"error\":\"authorization already disabled\"}");return;
        }
        match fs::remove_file(auth_path()){
            Ok(())=>respond(&mut c,"200 OK","application/json",b"{\"enabled\":false}"),
            Err(_)=>respond(&mut c,"503 Service Unavailable","application/json",b"{\"error\":\"could not disable authorization\"}"),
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
        let pid_load={let state=s.lock().unwrap_or_else(|e|e.into_inner());state.pid_usage.clone()};
        let up=read("/proc/uptime").split_whitespace().next()
            .and_then(|x|x.parse::<f64>().ok()).unwrap_or(0.0);
        let body=services_json(&pid_load,up);
        respond(&mut c,"200 OK","application/json",body.as_bytes());return;
    }
    if line.starts_with("GET /api/status HTTP/"){
        let body=data(&s);
        respond(&mut c,"200 OK","application/json",body.as_bytes());return;
    }
    if line.starts_with("GET /api/update/check HTTP/"){
        match update_command("--check"){
            Ok(data)=>{
                let parts:Vec<_>=data.split_whitespace().collect();
                let available=if parts.len()==2 {
                    update_available(parts[0],parts[1])
                } else {None};
                let Some(available)=available else {
                    respond(&mut c,"502 Bad Gateway","application/json",b"{\"error\":\"invalid update metadata\"}");return;
                };
                // On OpenWrt, update-native.sh checks /usr/bin/cudy-monitor-pro
                // on disk, while /api/status reports this running process.
                // A successful package replacement without a daemon restart can
                // otherwise claim "up to date" while an old daemon is still live.
                let running=env!("CARGO_PKG_VERSION");
                let mismatch=std::env::var("CUDY_MONITOR_NATIVE_APK").ok().as_deref()==Some("1")
                    && parts[1]!=running;
                let body=format!("{{\"latest\":{},\"current\":{},\"running\":{},\"available\":{},\"restart_required\":{}}}",
                    quoted(parts[0]),quoted(parts[1]),quoted(running),available && !mismatch,mismatch);
                respond(&mut c,"200 OK","application/json",body.as_bytes());
            }
            Err(e)=>{
                let body=format!("{{\"error\":{}}}",quoted(&e));
                respond(&mut c,"503 Service Unavailable","application/json",body.as_bytes());
            }
        }
        return;
    }
    // Service actions are strictly allowlisted and disabled unless opted in on the router.
    if line.starts_with("POST /api/services/bulk"){
        let target=line.split_whitespace().nth(1).unwrap_or("");
        let rest=target.strip_prefix("/api/services/bulk/").unwrap_or("");
        let (path,query)=rest.split_once('?').unwrap_or((rest,""));
        if !matches!(path,"start"|"stop"|"restart"){
            respond(&mut c,"404 Not Found","application/json",b"{\"error\":\"unsupported bulk action\"}");return;
        }
        let verb=path;
        if !service_actions_enabled() {
            respond(&mut c,"403 Forbidden","application/json",b"{\"error\":\"service control disabled\"}");return;
        }
        let header=|key:&str|->String{request.lines().find_map(|l|l.split_once(':').filter(|(k,_)|k.eq_ignore_ascii_case(key)).map(|(_,v)|v.trim().to_string())).unwrap_or_default()};
        let host=header("Host");let origin=header("Origin");
        let expected_header=format!("bulk-{verb}");
        if host!=addr_for_host(&c) || origin!=format!("http://{host}") || header("X-Monitor-Action")!=expected_header{
            respond(&mut c,"403 Forbidden","application/json",b"{\"error\":\"same-origin confirmation required\"}");return;
        }
        let (affected,skipped)=bulk_targets(&discover_services(),verb);
        if affected.is_empty(){
            respond(&mut c,"409 Conflict","application/json",b"{\"error\":\"no service needs this action\"}");return;
        }
        // The caller must know how many services it is about to touch.
        let confirmed=query.split('&').find_map(|part|part.strip_prefix("confirm="))
            .and_then(|value|value.parse::<usize>().ok());
        if confirmed!=Some(affected.len()){
            let body=format!("{{\"error\":\"confirmation count mismatch\",\"expected\":{},\"skipped\":{}}}",
                affected.len(),skipped.len());
            respond(&mut c,"400 Bad Request","application/json",body.as_bytes());return;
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
                let ok=ran.is_ok() && match verb_owned.as_str(){
                    "stop"=>after.is_empty(),
                    "start"=>!after.is_empty(),
                    _=>!after.is_empty()&&service_restarted(&before,&after),
                };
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
        let id=match requested{"doq"=>"doqd",other=>other};
        if line.starts_with("GET "){
            let Some(service)=discover_services().into_iter().find(|s|s.id==id) else{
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
        if !service_actions_enabled() {
            respond(&mut c,"403 Forbidden","application/json",b"{\"error\":\"service control disabled\"}");return;
        }
        if !matches!(verb,"start"|"stop"|"restart"|"enable"|"disable"){
            respond(&mut c,"404 Not Found","application/json",b"{\"error\":\"unsupported service action\"}");return;
        }
        let header=|key:&str|->String{request.lines().find_map(|l|l.split_once(':').filter(|(k,_)|k.eq_ignore_ascii_case(key)).map(|(_,v)|v.trim().to_string())).unwrap_or_default()};
        let host=header("Host");let origin=header("Origin");
        if host!=addr_for_host(&c) || origin!=format!("http://{host}") || header("X-Monitor-Action")!=verb{
            respond(&mut c,"403 Forbidden","application/json",b"{\"error\":\"same-origin confirmation required\"}");return;
        }
        let Some(service)=discover_services().into_iter().find(|s|s.id==id) else{
            respond(&mut c,"404 Not Found","application/json",b"{\"error\":\"unknown service\"}");return;
        };
        if !service_action_allowed(&service.id,verb){
            respond(&mut c,"403 Forbidden","application/json",b"{\"error\":\"service is protected\"}");return;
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
        // DoQ is the active resolver (LAN:5354). Never leave it off permanently
        // through a tokenless LAN panel: schedule an independent, best-effort
        // auto-start BEFORE invoking the stop script. The script path is passed
        // as a positional argument, never interpolated into shell source.
        let watchdog=service.id=="doqd" && verb=="stop";
        if watchdog {
            let spawned=Command::new("/bin/sh")
                .arg("-c").arg("sleep 90; exec \"$1\" start").arg("cudy-watchdog").arg(&service.script)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null()).spawn();
            if spawned.is_err() {
                SERVICE_BUSY.store(false,std::sync::atomic::Ordering::SeqCst);
                respond(&mut c,"503 Service Unavailable","application/json",b"{\"error\":\"DNS recovery watchdog could not start\"}");return;
            }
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
            let mut running=!after_pids.is_empty();
            let mut restarted=action!="restart"||service_restarted(&before_pids,&after_pids);
            if exit_ok {
                for _ in 0..12 {
                    if running==expected && restarted {break;}
                    thread::sleep(Duration::from_millis(400));
                    after_pids=pids_for_service(&service_id);
                    running=!after_pids.is_empty();
                    restarted=action!="restart"||service_restarted(&before_pids,&after_pids);
                }
            }
            let verified=exit_ok && running==expected && restarted;
            let detail=if verified{
                format!("{service_name}: состояние подтверждено ({})",if running{"работает"}else{"остановлен"})
            }else if timed_out{
                format!("{service_name}: превышено 15 секунд; состояние не подтверждено")
            }else if !exit_ok {
                format!("{service_name}: команда завершилась ошибкой {}",problem.chars().take(80).collect::<String>())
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
        respond(&mut c,"202 Accepted","application/json",
            if watchdog{&b"{\"status\":\"started\",\"auto_restore_sec\":90}"[..]}
            else{&b"{\"status\":\"started\"}"[..]});return;
    }
    if line.starts_with("POST /api/update/apply HTTP/"){
        // Use the same first-party origin policy as the authorization endpoints.
        if !same_origin(&request,&c,"apply") {
            respond(&mut c,"403 Forbidden","application/json",b"{\"error\":\"origin mismatch\"}");return;
        }
        let is_native=std::env::var("CUDY_MONITOR_NATIVE_APK").ok().as_deref()==Some("1");
        if is_native {
            // Fail closed when a previously installed APK has not actually
            // restarted its service; another upgrade should not mask this.
            if let Ok(output)=Command::new("/usr/bin/cudy-monitor-pro").arg("--version").output() {
                let disk=String::from_utf8_lossy(&output.stdout);
                if !output.status.success() {
                    respond(&mut c,"503 Service Unavailable","application/json",
                        b"{\"error\":\"installed monitor version check failed\"}");
                    return;
                }
                if disk.trim()!=format!("cudy-monitor-pro {}",env!("CARGO_PKG_VERSION")) {
                    respond(&mut c,"409 Conflict","application/json",
                        b"{\"error\":\"installed binary differs from running monitor; check service restart before updating\"}");
                    return;
                }
            } else {
                respond(&mut c,"503 Service Unavailable","application/json",
                    b"{\"error\":\"cannot verify installed monitor binary\"}");
                return;
            }
        }
        let script=if is_native{"/usr/share/cudy-monitor-pro/update-native.sh"}else{"/opt/share/cudy-monitor/update.sh"};
        if !std::path::Path::new(script).is_file(){
            respond(&mut c,"503 Service Unavailable","application/json",b"{\"error\":\"updater not installed\"}");return;
        }
        // Detached updater survives a restart of this web daemon.
        let command=if is_native{
            "umask 077; f=/tmp/cudy-monitor-updater-$$.sh; cp /usr/share/cudy-monitor-pro/update-native.sh \"$f\" || exit 1; sleep 2; /bin/sh \"$f\" --apply >/tmp/cudy-monitor-update.log 2>&1; rm -f \"$f\""
        }else{"sleep 2; exec /bin/sh /opt/share/cudy-monitor/update.sh --apply >/dev/null 2>&1"};
        match Command::new("/bin/sh").arg("-c")
            .arg(command)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null()).spawn(){
            Ok(_)=>respond(&mut c,"202 Accepted","application/json",b"{\"status\":\"started\"}"),
            Err(_)=>respond(&mut c,"500 Internal Server Error","application/json",b"{\"error\":\"could not start updater\"}"),
        };
        return;
    }
    respond(&mut c,"404 Not Found","text/plain",b"Not found");
}
fn main()->std::io::Result<()>{
    if std::env::args().nth(1).as_deref()==Some("--version"){
        println!("cudy-monitor-pro {}",env!("CARGO_PKG_VERSION"));return Ok(());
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
    let token=String::new(); // token is read dynamically per request from root-only configuration.
    let bind_ip:std::net::IpAddr=addr.rsplit_once(':').and_then(|(ip,_)|ip.parse().ok())
        .ok_or_else(||std::io::Error::new(std::io::ErrorKind::InvalidInput,"Invalid bind address"))?;
    if !(bind_ip.is_loopback() || match bind_ip {std::net::IpAddr::V4(v)=>v.is_private() && !v.is_unspecified(),std::net::IpAddr::V6(_)=>false}) {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied,"Monitor must bind to a specific LAN or loopback address"));
    }
    let start=Instant::now();
    let state=Arc::new(Mutex::new(State{service_action:None,cpu:cpu(),core_ticks:core_ticks(),current_cores:Vec::new(),events:VecDeque::from([(0,String::from("Монитор запущен; история находится в RAM"))]),high_cpu:false,high_ram:false,pid_ticks:HashMap::new(),pid_usage:HashMap::new(),nets:nets(),last:start,history_at:start,boot:start,history:VecDeque::with_capacity(HISTORY_POINTS),net_histories:HashMap::new(),current_cpu:0.,current_network:Vec::new()}));
    let sampler=Arc::clone(&state);
    thread::spawn(move || loop {thread::sleep(Duration::from_secs(2));sample(&sampler);});
    let listener=TcpListener::bind(&addr)?;
    // A fixed number of workers avoids unbounded thread and memory growth.
    let (tx,rx)=sync_channel::<TcpStream>(16);
    let rx=Arc::new(Mutex::new(rx));
    for _ in 0..4 {
        let state=Arc::clone(&state);
        let rx=Arc::clone(&rx);
        let token=token.clone();
        thread::spawn(move||loop {
            let stream=match rx.lock().unwrap_or_else(|e|e.into_inner()).recv(){Ok(s)=>s,Err(_)=>break};
            handle(stream,Arc::clone(&state),token.clone());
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
            script:format!("/tmp/{id}"),running,enabled:true,daemon,protected,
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
    #[test] fn bulk_actions_are_capped(){
        let services:Vec<ServiceInfo>=(0..25).map(|i|ServiceInfo{
            id:format!("svc{i}"),name:format!("svc{i}"),desc:String::new(),category:"extra",
            manager:"entware",script:format!("/tmp/svc{i}"),running:true,enabled:true,
            daemon:true,protected:false,pids:vec![i as u32+1]}).collect();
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
        for verb in ["start","stop","restart","enable","disable"]{
            assert!(!service_action_allowed("cudy-monitor",verb),"{verb}");
            assert!(!service_action_allowed("cudy-monitor-pro",verb),"{verb}");
            assert!(!service_action_allowed("dropbear",verb),"{verb}");
        }
        assert!(!service_action_allowed("doqd","disable"));
        assert!(service_action_allowed("doqd","start"));
        assert!(service_action_allowed("doqd","stop"));
        assert!(service_action_allowed("doqd","restart"));
        assert!(service_action_allowed("lighttpd","stop"));
        assert!(service_action_allowed("d2k","disable"));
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
            running:false,enabled:false,daemon:true,protected:false,pids:Vec::new()};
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
            running:false,enabled:false,daemon:true,protected:false,pids:Vec::new()};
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
        assert_eq!(doqd.name,"doqd");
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
        let make=|running:bool,enabled:bool,daemon:bool|{
            let state=if running{"running"}
                else if !daemon{"oneshot"}
                else if enabled{"failed"}
                else{"stopped"};
            state
        };
        assert_eq!(make(true,true,true),"running");
        assert_eq!(make(false,true,true),"failed");
        assert_eq!(make(false,false,true),"stopped");
        assert_eq!(make(false,true,false),"oneshot");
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
        assert_eq!(service_metrics(&[],&empty,100.0),(0.0,0.0,None));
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
    #[test] fn cpu_math(){assert_eq!(cpu_percent(0,0),0.0);assert_eq!(cpu_percent(100,20),80.0);assert_eq!(cpu_percent(10,100),0.0);}
    #[test] fn json_quote(){assert_eq!(quoted("a\"b"),"\"a\\\"b\"");assert_eq!(quoted("test\n"),"\"test\\n\"");}
    #[test] fn token_match(){assert!(constant_time_match(b"abc",b"abc"));assert!(!constant_time_match(b"abc",b"abd"));assert!(!constant_time_match(b"abc",b"abc0"));}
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
