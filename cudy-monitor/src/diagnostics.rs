//! Passive, bounded and minimized diagnostic evidence. No active DNS/Internet probes,
//! no command arguments from requests, no raw log text outside this collector.
use serde_json::{json,Value};
use std::{collections::{VecDeque,hash_map::RandomState},hash::{BuildHasher,Hash,Hasher},io::Read,path::Path,process::Command,time::Duration};
const MAX_BYTES:usize=32*1024;
const MAX_LINES:usize=80;
pub const INTERVAL_SEC:u64=30;
const STALE_SEC:u64=75;
const WINDOW_SEC:u64=120;
const RETAIN_SEC:u64=600;
#[derive(Copy,Clone,Debug,PartialEq,Eq)] pub enum Source{Keenetic,OpenWrt,LocalSyslog}
impl Source{fn label(self)->&'static str{match self{Self::Keenetic=>"ndmc_show_log_once",Self::OpenWrt=>"openwrt_logread",Self::LocalSyslog=>"local_logread"}}}
// Use the same capped process-group runner as Home LAN, with a separate
// diagnostic byte/time budget. No unbounded logread fallback.
fn bounded_output(command:Command)->Option<String>{
 crate::bounded_command::capture(command,Duration::from_millis(1200),MAX_BYTES).map(|data|String::from_utf8_lossy(&data).into_owned())
}
fn fixed_tool(name:&str,entware:bool)->Option<String>{
 let opt=std::fs::canonicalize("/opt").ok();
 for base in ["/sbin","/usr/sbin","/bin","/usr/bin","/opt/sbin","/opt/bin"]{
  if !entware&&base.starts_with("/opt/"){continue}
  let candidate=format!("{base}/{name}");let Ok(real)=std::fs::canonicalize(&candidate)else{continue};
  if !entware&&(real.starts_with(Path::new("/opt"))||opt.as_ref().is_some_and(|p|real.starts_with(p))){continue}
  if real.is_file(){return Some(candidate)}
 }None
}
fn source_entries(source:Source,text:&str)->Vec<String>{
 if source==Source::Keenetic{super::keenetic_log_events(text).into_iter().filter(|x|!super::is_ndmc_session_housekeeping(x)).rev().take(MAX_LINES).collect::<Vec<_>>().into_iter().rev().collect()}
 else{text.lines().filter(|x|!x.trim().is_empty()).rev().take(MAX_LINES).map(|x|x.chars().take(512).collect()).collect::<Vec<String>>().into_iter().rev().collect()}
}
// The main program passes a debug-only loopback fixture path, never a request parameter.
pub fn fixture(path:&str,native:bool)->Option<(Source,Vec<String>)>{
 if !cfg!(debug_assertions){return None}let mut bytes=Vec::new();std::fs::File::open(path).ok()?.take((MAX_BYTES+1) as u64).read_to_end(&mut bytes).ok()?;if bytes.len()>MAX_BYTES{return None}let source=if native{Source::OpenWrt}else{Source::Keenetic};Some((source,source_entries(source,&String::from_utf8_lossy(&bytes))))
}
pub fn collect(native:bool)->Option<(Source,Vec<String>)>{
 if !native{if let Some(path)=fixed_tool("ndmc",false){let mut cmd=Command::new(path);cmd.args(["-c","show log once"]);if let Some(text)=bounded_output(cmd){let entries=source_entries(Source::Keenetic,&text);if !entries.is_empty(){return Some((Source::Keenetic,entries))}}}}
 let source=if native{Source::OpenWrt}else{Source::LocalSyslog};let mut cmd=Command::new(fixed_tool("logread",!native)?);cmd.args(["-l","100"]);bounded_output(cmd).map(|text|(source,source_entries(source,&text)))
}
#[derive(Clone,Copy,Debug)]enum Kind{Dns=0,Wan=1,System=2}
impl Kind{fn idx(self)->usize{self as usize}fn all()->[Self;3]{[Self::Dns,Self::Wan,Self::System]}fn meta(self)->(&'static str,&'static str,&'static str){match self{
 Self::Dns=>("reported_dns_errors","Повторяющиеся сообщения об ошибках DNS","Проверьте журнал и состояние DNS-службы вручную. Не меняйте DNS автоматически."),
 Self::Wan=>("reported_network_errors","Повторяющиеся сетевые ошибки в журнале","Проверьте состояние подключения и таблицу маршрутов. Не перезапускайте сеть автоматически."),
 Self::System=>("reported_system_errors","Повторяющиеся ошибки системного журнала","Откройте журнал на роутере и проверьте сообщения. Причина не определена.")}}}
fn month(s:&str)->bool{matches!(s,"Jan"|"Feb"|"Mar"|"Apr"|"May"|"Jun"|"Jul"|"Aug"|"Sep"|"Oct"|"Nov"|"Dec")}
fn day(s:&str)->bool{s.parse::<u8>().is_ok_and(|v|(1..=31).contains(&v))&&s.len()<=2}
fn clock(s:&str)->bool{let bytes=s.as_bytes();bytes.len()==8&&bytes.iter().all(|b|b.is_ascii())&&bytes[2]==b':'&&bytes[5]==b':'&&[&s[0..2],&s[3..5],&s[6..8]].iter().all(|v|v.bytes().all(|b|b.is_ascii_digit()))&&s[0..2].parse::<u8>().is_ok_and(|v|v<=23)&&s[3..5].parse::<u8>().is_ok_and(|v|v<=59)&&s[6..8].parse::<u8>().is_ok_and(|v|v<=60)}
fn error_facility(token:&str)->bool{token.split_once('.').is_some_and(|(facility,severity)|matches!(facility,"daemon"|"kern"|"user"|"syslog"|"auth"|"authpriv"|"local0"|"local1"|"local2"|"local3"|"local4"|"local5"|"local6"|"local7")&&matches!(severity,"err"|"crit"|"alert"|"emerg"))}
fn program_kind(program:Option<&str>,component:Option<&str>)->Kind{
 let program=program.and_then(|v|v.strip_suffix(':')).unwrap_or("").split('[').next().unwrap_or("").to_ascii_lowercase();
 match program.as_str(){
  "dnsmasq"|"doqd"|"smartdns"|"unbound"=>Kind::Dns,
  "netifd"|"pppd"|"pppoe"=>Kind::Wan,
  "ndm"=>{let component=component.unwrap_or("").to_ascii_lowercase();if component.starts_with("dns::"){Kind::Dns}else if component.starts_with("network::"){Kind::Wan}else{Kind::System}},
  _=>Kind::System
 }
}
fn classify(source:Source,line:&str)->Option<Kind>{
 // Accept a known prefix only, never severity-like text quoted in a message.
 if source==Source::Keenetic{
  let line=line.trim_start();let b=line.as_bytes();if b.len()<4||!matches!(b[0],b'E'|b'C'|b'F')||b[1]!=b' '||b[2]!=b'['{return None}
  let (stamp,rest)=line[3..].split_once(']')?;let fields=stamp.split_whitespace().collect::<Vec<_>>();
  if fields.len()!=3||!month(fields[0])||!day(fields[1])||!clock(fields[2]){return None}
  let mut parts=rest.split_whitespace();return Some(program_kind(parts.next(),parts.next()))
 }
 let parts=line.split_whitespace().collect::<Vec<_>>();
 let severity=if parts.len()>=6&&matches!(parts[0],"Mon"|"Tue"|"Wed"|"Thu"|"Fri"|"Sat"|"Sun")&&month(parts[1])&&day(parts[2])&&clock(parts[3])&&parts[4].len()==4&&parts[4].bytes().all(|b|b.is_ascii_digit()){5}
 else if parts.len()>=4&&month(parts[0])&&day(parts[1])&&clock(parts[2]){3}else{0};
 if !error_facility(parts.get(severity)?){return None}
 Some(program_kind(parts.get(severity+1).copied(),parts.get(severity+2).copied()))
}
#[derive(Clone,Default)]struct Slot{observed:VecDeque<u64>,last:Option<u64>,since:u64,count:u32,source:Option<Source>,valid_epoch:bool}
impl Slot{fn note(&mut self,now:u64,src:Source){while self.observed.front().is_some_and(|v|now.saturating_sub(*v)>WINDOW_SEC){self.observed.pop_front();}if self.observed.len()==64{self.observed.pop_front();}self.observed.push_back(now);if self.observed.len()>=2{if self.last.map_or(true,|old|now.saturating_sub(old)>WINDOW_SEC)||self.source!=Some(src)||!self.valid_epoch{self.since=*self.observed.front().unwrap_or(&now);self.count=0;}self.count=self.observed.len() as u32;self.last=Some(now);self.source=Some(src);self.valid_epoch=true;}}
 fn item(&self,kind:Kind,now:u64,fresh:bool,current:Option<Source>)->Option<Value>{let last=self.last?;if now.saturating_sub(last)>RETAIN_SEC{return None}let active=fresh&&self.valid_epoch&&self.source==current&&now.saturating_sub(last)<=WINDOW_SEC;let (id,title,advice)=kind.meta();Some(json!({"id":id,"kind":id,"severity":"warning","source":self.source?.label(),"title":title,"detail":if active{"Не менее двух новых сообщений уровня ошибки обнаружено после контрольного чтения. Это сообщения журнала, не диагноз."}else{"Новые повторения не подтверждены или источник устарел; восстановление не установлено."},"state":if active{"active"}else{"unconfirmed"},"since_sec":self.since,"updated_sec":last,"count":self.count,"evidence":{"scope":"new_log_messages_since_observation","window_sec":WINDOW_SEC,"count":self.count,"advice":advice}}))}}
#[derive(Clone)]pub struct Diagnostics{key:RandomState,previous:Vec<u64>,source:Option<Source>,quality:&'static str,log_at:Option<u64>,slots:[Slot;3]}
impl Default for Diagnostics{fn default()->Self{Self{key:RandomState::new(),previous:Vec::new(),source:None,quality:"warming",log_at:None,slots:Default::default()}}}
impl Diagnostics{
 pub fn observe(&mut self,now:u64,reading:Option<(Source,Vec<String>)>){
  // A stale sampling gap cannot legitimately bridge observation epochs, even
  // if the resumed journal still overlaps the old tail. Rebaseline first.
  if self.log_at.is_some_and(|at|now.saturating_sub(at)>STALE_SEC){self.source=None;self.previous.clear();for s in &mut self.slots{s.observed.clear();s.valid_epoch=false}}
  self.log_at=Some(now);let Some((source,lines))=reading else{self.quality="unavailable";self.previous.clear();self.source=None;for s in &mut self.slots{s.observed.clear();s.valid_epoch=false}return};
  let hashes:Vec<_>=lines.iter().take(MAX_LINES).map(|x|{let mut h=self.key.build_hasher();x.hash(&mut h);h.finish()}).collect();
  if self.source!=Some(source){self.source=Some(source);self.previous=hashes;self.quality="warming";for s in &mut self.slots{s.observed.clear();s.valid_epoch=false}return}
  let overlap=(1..=self.previous.len().min(hashes.len())).rev().find(|&n|self.previous[self.previous.len()-n..]==hashes[..n]);
  // No overlap may mean wrap/rotation. We cannot assign unseen historical lines
  // to a current window; rebaseline instead of pretending they are new.
  let start=if self.previous.is_empty(){0}else if let Some(n)=overlap{n}else{self.previous=hashes;self.quality="warming";for s in &mut self.slots{s.observed.clear();s.valid_epoch=false}return};
  for line in lines.iter().take(MAX_LINES).skip(start){if let Some(kind)=classify(source,line){self.slots[kind.idx()].note(now,source)}}
  self.previous=hashes;self.quality="ok";
 }
 pub fn enrich(&self,mut alerts:Value,now:u64,route:&str)->Value{
  let stale=self.log_at.is_some_and(|at|now.saturating_sub(at)>STALE_SEC);let quality=if stale{"stale"}else{self.quality};let fresh=quality=="ok";
  let items:Vec<_>=Kind::all().into_iter().filter_map(|k|self.slots[k.idx()].item(k,now,fresh,self.source)).collect();
  let active=|id:&str|items.iter().any(|x|x["id"]==id&&x["state"]=="active");
  let route_state=match route{"main_ipv4_route"=>"present","missing"=>"missing","ambiguous"=>"ambiguous",_=>"unavailable"};
  alerts["checks"]["logs"]=json!(quality);alerts["checks"]["dns"]=json!(if active("reported_dns_errors"){"reported_errors"}else{"unavailable"});alerts["checks"]["wan"]=json!(if active("reported_network_errors"){"reported_errors"}else{"unavailable"});
  // Existing C2 resource availability remains intact; extra sources describe
  // availability separately and never turn a route into connectivity proof.
  alerts["diagnostics"]=json!({"schema_version":1,"logs":{"quality":quality,"source":self.source.map(Source::label),"sample_age_sec":self.log_at.map(|at|now.saturating_sub(at)),"timestamp_basis":"monitor_boot_elapsed_observation","window_sec":WINDOW_SEC,"max_lines":MAX_LINES},"wan":{"source":"/proc/net/route","main_ipv4_default_route":route_state,"internet_reachability":"unavailable"},"dns":{"source":self.source.map(Source::label),"reachability":"unavailable","reported_errors":active("reported_dns_errors")}});
  if let Some(arr)=alerts["items"].as_array_mut(){arr.extend(items)}alerts
 }
}
#[cfg(test)]mod tests{use super::*;
 fn feed(d:&mut Diagnostics,now:u64,lines:&[&str]){d.observe(now,Some((Source::OpenWrt,lines.iter().map(|x|x.to_string()).collect())))}
 fn show(d:&Diagnostics,now:u64,route:&str)->Value{d.enrich(json!({"checks":{},"items":[]}),now,route)}
 #[test]fn baseline_overlap_dedupe_ttl_and_no_reachability(){let mut d=Diagnostics::default();let a="daemon.err dnsmasq: synthetic failure";let b="daemon.err dnsmasq: synthetic timeout";let info="daemon.info dnsmasq: error quoted in info";
  feed(&mut d,0,&[a,b]);assert_eq!(show(&d,0,"main_ipv4_route")["items"].as_array().unwrap().len(),0);
  feed(&mut d,30,&[a,b]);assert_eq!(show(&d,30,"main_ipv4_route")["checks"]["dns"],"unavailable");
  feed(&mut d,60,&[a,b,info,a]);assert!(show(&d,60,"main_ipv4_route")["items"].as_array().unwrap().is_empty());
  feed(&mut d,90,&[a,b,info,a,b]);let v=show(&d,90,"main_ipv4_route");assert_eq!(v["items"][0]["count"],2);assert_eq!(v["items"][0]["state"],"active");assert_eq!(v["diagnostics"]["wan"]["internet_reachability"],"unavailable");assert!(!v.to_string().contains("synthetic"));
  feed(&mut d,120,&[a,b,info,a,b]);assert_eq!(show(&d,120,"missing")["items"][0]["count"],2);assert_eq!(show(&d,120,"missing")["diagnostics"]["wan"]["main_ipv4_default_route"],"missing");
  d.observe(125,None);feed(&mut d,130,&[a,b]);feed(&mut d,160,&[a,b]);assert_eq!(show(&d,160,"missing")["items"][0]["state"],"unconfirmed");
  assert_eq!(show(&d,210,"ambiguous")["items"][0]["state"],"unconfirmed");assert!(show(&d,800,"unavailable")["items"].as_array().unwrap().is_empty());}
 #[test]fn source_severity_and_minimization(){assert!(classify(Source::Keenetic,"I [Nov 11 13:54:03] dnsmasq: error").is_none());assert!(matches!(classify(Source::Keenetic,"E [Nov 11 13:54:03] dnsmasq: reported error"),Some(Kind::Dns)));assert!(matches!(classify(Source::LocalSyslog,"daemon.err netifd: reported error"),Some(Kind::Wan)));assert!(matches!(classify(Source::OpenWrt,"kern.crit synthetic error"),Some(Kind::System)));assert!(classify(Source::OpenWrt,"daemon.info quoted daemon.err dnsmasq").is_none());}
 #[test]fn positioned_severity_and_source_attribution(){
  assert!(classify(Source::OpenWrt,"arbitrary message quoted daemon.err dnsmasq: fake").is_none());
  assert!(classify(Source::OpenWrt,"Mon Nov 11 13:54:02 2026 daemon.info other: quoted daemon.err dnsmasq:").is_none());
  assert!(matches!(classify(Source::OpenWrt,"Mon Nov 11 13:54:03 2026 daemon.err dnsmasq[812]: failure"),Some(Kind::Dns)));
  assert!(matches!(classify(Source::LocalSyslog,"Nov 11 13:54:03 daemon.err netifd: failure"),Some(Kind::Wan)));
  assert!(matches!(classify(Source::OpenWrt,"daemon.err other: quoted dnsmasq: fake"),Some(Kind::System)));
  assert!(matches!(classify(Source::Keenetic,"E [Nov 11 13:54:03] ndm: Dns::Resolver: failure"),Some(Kind::Dns)));
  assert!(classify(Source::Keenetic,"E [malformed] dnsmasq: misleading").is_none());
  assert!(!clock("🦀:aa:🐍"));
 }
 #[test]fn stale_gap_rebaselines_even_if_tail_overlaps(){
  let mut d=Diagnostics::default();let a="daemon.err dnsmasq: prior";let b="daemon.err dnsmasq: one";let c="daemon.err dnsmasq: another";
  feed(&mut d,0,&[a]);feed(&mut d,20,&[a,b]);assert!(show(&d,20,"missing")["items"].as_array().unwrap().is_empty());
  feed(&mut d,100,&[a,b,c]);assert_eq!(show(&d,100,"missing")["diagnostics"]["logs"]["quality"],"warming");assert!(show(&d,100,"missing")["items"].as_array().unwrap().is_empty());
  feed(&mut d,130,&[a,b,c]);assert!(show(&d,130,"missing")["items"].as_array().unwrap().is_empty());
 }
 #[test]fn unknown_source_rotation_no_false_error(){let mut d=Diagnostics::default();feed(&mut d,0,&["daemon.err netifd: old"]);feed(&mut d,30,&["daemon.err netifd: new","daemon.err netifd: another"]);assert!(show(&d,30,"unavailable")["items"].as_array().unwrap().is_empty());d.observe(60,None);assert_eq!(show(&d,60,"missing")["checks"]["logs"],"unavailable");assert!(show(&d,60,"missing")["items"].as_array().unwrap().is_empty());assert!(std::mem::size_of::<Diagnostics>()<1024)}
}
