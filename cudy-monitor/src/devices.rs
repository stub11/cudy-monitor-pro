//! Passive, bounded and private L2/lease inventory. This is not a scanner or
//! physical-topology detector. The handler must authenticate before calling it.
use serde_json::{json, Value};
use std::{collections::{BTreeMap,BTreeSet,hash_map::RandomState},fs,hash::{BuildHasher,Hash,Hasher},io::Read,net::Ipv4Addr,os::unix::fs::MetadataExt,path::{Path,PathBuf},time::{Instant,SystemTime,UNIX_EPOCH}};
const SOURCE_LIMIT:usize=64*1024;
const ROW_LIMIT:usize=512;
const DEVICE_LIMIT:usize=128;
const IFACE_LIMIT:usize=128;
const DETAIL_LIMIT:usize=16;
const TTL_SEC:u64=15;
const STALE_SEC:u64=30;
const CLOCK_MAX:u64=4_102_444_800;
const CLOCK_MIN:u64=1_577_836_800; // 2020-01-01; unsynced clocks do not prove expiry.

#[derive(Clone, Copy, PartialEq, Eq)] enum Quality{Ok,Partial,Unavailable}
impl Quality{fn label(self)->&'static str{match self{Self::Ok=>"ok",Self::Partial=>"partial",Self::Unavailable=>"unavailable"}}}
struct TextSource{body:String,quality:Quality}
fn read_source(path:&Path,lease_uid:Option<u32>)->TextSource{
    let unavailable=||TextSource{body:String::new(),quality:Quality::Unavailable};
    // Lease files in /tmp may not be trusted blindly. Refuse symlinks, pipes,
    // directories and untrusted owners (root/dnsmasq; debug fixture permits caller UID).
    let before=if let Some(uid)=lease_uid {
        let Ok(meta)=fs::symlink_metadata(path) else{return unavailable()};
        if !meta.file_type().is_file()||meta.uid()!=uid||meta.mode()&0o002!=0{return unavailable()}
        Some((meta.dev(),meta.ino()))
    }else{None};
    let Ok(file)=fs::File::open(path) else{return unavailable()};
    if !file.metadata().is_ok_and(|m|m.is_file()&&before.map_or(true,|id|id==(m.dev(),m.ino()))){return unavailable()}
    let mut bytes=Vec::new();
    if file.take((SOURCE_LIMIT+1) as u64).read_to_end(&mut bytes).is_err(){return unavailable()}
    let mut quality=Quality::Ok;
    if bytes.len()>SOURCE_LIMIT{
        quality=Quality::Partial;bytes.truncate(SOURCE_LIMIT);
        let end=bytes.iter().rposition(|b|*b==b'\n').map(|i|i+1).unwrap_or(0);bytes.truncate(end);
    }
    let body=match String::from_utf8(bytes){Ok(s)=>s,Err(e)=>{quality=Quality::Partial;String::from_utf8_lossy(e.as_bytes()).into_owned()}};
    TextSource{body,quality}
}
fn rooted(root:&str,path:&str)->PathBuf{PathBuf::from(format!("{root}{path}"))}
fn lease_source(root:&str)->TextSource{
    let path=rooted(root,"/tmp/dhcp.leases");
    let unavailable=||TextSource{body:String::new(),quality:Quality::Unavailable};
    let Ok(meta)=fs::symlink_metadata(&path)else{return unavailable()};
    let uid=meta.uid();
    // Native dnsmasq may write as its dedicated system account, not root.
    let trusted=uid==0||(cfg!(debug_assertions)&&!root.is_empty())||read_source(&rooted(root,"/etc/passwd"),None).body.lines().any(|line|{
        let f=line.split(':').take(4).collect::<Vec<_>>();f.len()==4&&f[0]=="dnsmasq"&&f[2].parse::<u32>().ok()==Some(uid)
    });
    if !trusted{return unavailable()}
    read_source(&path,Some(uid))
}
fn small_sysfs(path:&Path)->String{
    let Ok(file)=fs::File::open(path)else{return String::new()};
    if !file.metadata().is_ok_and(|m|m.is_file()){return String::new()}
    let mut buffer=String::new();
    if file.take(128).read_to_string(&mut buffer).is_err(){return String::new()}buffer
}
fn mac(raw:&str)->Option<String>{
    if raw.len()!=17{return None}
    let bytes=raw.split(':').map(|p|if p.len()==2&&p.bytes().all(|b|b.is_ascii_hexdigit()){u8::from_str_radix(p,16).ok()}else{None}).collect::<Option<Vec<_>>>()?;
    // Reject multicast, broadcast, all-zero, malformed. Locally administered is valid.
    if bytes.len()!=6||bytes.iter().all(|b|*b==0)||bytes[0]&1!=0{return None}
    Some(bytes.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join(":"))
}
fn address(raw:&str)->Option<String>{let ip=raw.parse::<Ipv4Addr>().ok()?;
    (!ip.is_unspecified()&&!ip.is_multicast()&&!ip.is_broadcast()&&!ip.is_loopback()).then(||ip.to_string())}
fn iface(raw:&str)->Option<String>{(!raw.is_empty()&&raw.len()<=32&&raw.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'|b'.'|b'@'))&&raw!="lo").then(||raw.to_string())}
fn hostname(raw:&str)->Option<String>{
    if raw=="*"||raw.is_empty()||raw.len()>253||!raw.chars().all(|c|c.is_alphanumeric()||matches!(c,'.'|'-'|'_')){return None}
    Some(raw.to_string())
}
#[derive(Clone)] struct Address{address:String,source:&'static str,state:&'static str,expiration:Option<u64>,time_quality:&'static str}
#[derive(Clone)] struct Peer{mac:String,addresses:Vec<Address>,interfaces:BTreeSet<String>,names:BTreeSet<String>,lease_times:BTreeSet<(Option<u64>,&'static str)>,neighbor:bool}
impl Peer{fn new(mac:String)->Self{Self{mac,addresses:Vec::new(),interfaces:BTreeSet::new(),names:BTreeSet::new(),lease_times:BTreeSet::new(),neighbor:false}}
    fn add_address(&mut self,a:Address)->bool{
        if self.addresses.iter().any(|old|old.address==a.address&&old.source==a.source&&old.state==a.state&&old.expiration==a.expiration){return true}
        if self.addresses.len()>=DETAIL_LIMIT{return false}self.addresses.push(a);true
    }
}
fn peer<'a>(peers:&'a mut BTreeMap<String,Peer>,mac:String)->Option<&'a mut Peer>{
    if !peers.contains_key(&mac)&&peers.len()>=DEVICE_LIMIT{return None}
    Some(peers.entry(mac.clone()).or_insert_with(||Peer::new(mac)))
}
fn arp(source:TextSource,peers:&mut BTreeMap<String,Peer>)->Quality{
    let mut quality=source.quality;if quality==Quality::Unavailable{return quality}
    let mut lines=source.body.lines();
    if !lines.next().is_some_and(|s|s.starts_with("IP address")&&s.contains("HW address")){return Quality::Partial}
    for (i,line) in lines.enumerate(){
        if i>=ROW_LIMIT{quality=Quality::Partial;break}
        if line.trim().is_empty(){continue}
        let f:Vec<_>=line.split_whitespace().take(7).collect();
        if f.len()!=6{quality=Quality::Partial;continue}
        let Some(flags)=f[2].strip_prefix("0x").and_then(|v|u32::from_str_radix(v,16).ok())else{quality=Quality::Partial;continue};
        // Incomplete ARP entries are normal, not devices. Only Ethernet mappings.
        if flags&2==0||f[1]!="0x1"{continue}
        let (Some(ip),Some(hw),Some(interface))=(address(f[0]),mac(f[3]),iface(f[5]))else{quality=Quality::Partial;continue};
        let Some(p)=peer(peers,hw)else{quality=Quality::Partial;continue};
        if !p.add_address(Address{address:ip,source:"arp",state:if flags&4!=0{"static_arp"}else{"neighbor_cached"},expiration:None,time_quality:"not_applicable"}){quality=Quality::Partial;continue}
        p.neighbor=true;
        if p.interfaces.len()<DETAIL_LIMIT||p.interfaces.contains(&interface){p.interfaces.insert(interface);}else{quality=Quality::Partial;}
    }
    quality
}
fn leases(source:TextSource,peers:&mut BTreeMap<String,Peer>,now:u64)->Quality{
    let mut quality=source.quality;if quality==Quality::Unavailable{return quality}
    for (i,line) in source.body.lines().enumerate(){
        if i>=ROW_LIMIT{quality=Quality::Partial;break}
        if line.trim().is_empty(){continue}
        let f:Vec<_>=line.split_whitespace().take(6).collect();
        if f.len()!=5{quality=Quality::Partial;continue}
        let (Ok(expires),Some(hw),Some(ip))=(f[0].parse::<u64>(),mac(f[1]),address(f[2]))else{quality=Quality::Partial;continue};
        let (state,time_quality,expiration)=if expires==0{("leased","infinite",None)}
            else if !(CLOCK_MIN..=CLOCK_MAX).contains(&now)||!(CLOCK_MIN..=CLOCK_MAX).contains(&expires){("lease_unknown","unknown",None)}
            else if expires<=now{continue}else{("leased","valid",Some(expires))};
        let Some(p)=peer(peers,hw)else{quality=Quality::Partial;continue};
        if !p.add_address(Address{address:ip,source:"dhcp_lease",state,expiration,time_quality}){quality=Quality::Partial;continue}
        if p.lease_times.len()<DETAIL_LIMIT{p.lease_times.insert((expiration,time_quality));}else{quality=Quality::Partial;}
        if let Some(name)=hostname(f[3]){
            if p.names.len()<DETAIL_LIMIT{p.names.insert(name);}else{quality=Quality::Partial;}
        }else if f[3]!="*"{quality=Quality::Partial;}
    }
    quality
}
struct Interface {name:String,operstate:Option<String>,carrier:Option<bool>,master:Option<String>}
fn interfaces(root:&str)->(Quality,Vec<Interface>){
    let Ok(entries)=fs::read_dir(rooted(root,"/sys/class/net"))else{return (Quality::Unavailable,Vec::new())};
    let mut result=Vec::new();let mut quality=Quality::Ok;
    for (i,entry) in entries.enumerate(){
        if i>=IFACE_LIMIT{quality=Quality::Partial;break}
        let Ok(entry)=entry else{quality=Quality::Partial;continue};
        let raw=entry.file_name();let Some(raw)=raw.to_str()else{quality=Quality::Partial;continue};
        if raw=="lo"{continue}
        let Some(name)=iface(raw)else{quality=Quality::Partial;continue};
        let path=entry.path();
        // Kernel symlink or directory, not arbitrary fixture files.
        if !path.is_dir(){quality=Quality::Partial;continue}
        let oper=small_sysfs(&path.join("operstate"));
        let operstate=match oper.trim(){"up"|"down"|"unknown"|"dormant"|"lowerlayerdown"|"notpresent"|"testing"=>Some(oper.trim().to_string()),_=>None};
        let c=small_sysfs(&path.join("carrier"));
        let carrier=match c.trim(){"1"=>Some(true),"0"=>Some(false),_=>None};
        let master=fs::read_link(path.join("master")).ok().and_then(|p|p.file_name().and_then(|n|n.to_str()).and_then(iface));
        result.push(Interface{name,operstate,carrier,master});
    }
    result.sort_by(|a,b|a.name.cmp(&b.name));(quality,result)
}
fn opaque_id(seed:&RandomState,mac:&str)->String{let mut h=seed.build_hasher();mac.hash(&mut h);format!("peer:{:016x}",h.finish())}
fn scope(name:&str,wan:Option<&str>)->&'static str{if Some(name)==wan{"default_route"}else{"unknown"}}
fn collect_sources(root:&str,openwrt:bool,now:u64,wan:Option<&str>,seed:&RandomState)->Value{
    let mut peers=BTreeMap::new();
    // ARP first so a crowded lease file does not crowd observed mappings out.
    let arp_quality=arp(read_source(&rooted(root,"/proc/net/arp"),None),&mut peers);
    let dhcp_quality=if openwrt{leases(lease_source(root),&mut peers,now)}else{Quality::Unavailable};
    let (interface_quality,ifaces)=interfaces(root);
    let available=[arp_quality,dhcp_quality,interface_quality];
    let availability=if available.iter().all(|q|*q==Quality::Ok){"ok"}else if available.iter().all(|q|*q==Quality::Unavailable){"unavailable"}else{"partial"};
    let mut nodes=vec![json!({"id":"router","kind":"router","label":"Роутер"})];let mut links=Vec::new();let mut devices=Vec::new();
    let iface_names=ifaces.iter().map(|i|i.name.as_str()).collect::<BTreeSet<_>>();
    for interface in &ifaces {
        let id=format!("iface:{}",interface.name);
        nodes.push(json!({"id":id,"kind":"interface","label":interface.name,"operstate":interface.operstate,"carrier":interface.carrier,"scope":scope(&interface.name,wan),"source":"kernel_interface"}));
        links.push(json!({"from":"router","to":id,"relation":"has_interface","source":"kernel_interface","state":"observed"}));
        if let Some(master)=interface.master.as_deref().filter(|m|*m!=interface.name&&iface_names.contains(m)){
            links.push(json!({"from":id,"to":format!("iface:{master}"),"relation":"kernel_master","source":"kernel_master","state":"observed"}));
        }
    }
    for p in peers.values_mut(){
        let id=opaque_id(seed,&p.mac);
        let reported=(p.names.len()==1).then(||p.names.iter().next().unwrap().clone());
        let friendly=reported.as_deref().unwrap_or("Устройство без имени");
        let presence=if p.neighbor{"neighbor_cached"}else{"lease_only"};
        let (expires,lease_quality)=if p.lease_times.len()>1||p.addresses.iter().filter(|a|a.source=="dhcp_lease").count()>1{(None,"multiple")}else{p.lease_times.iter().next().copied().unwrap_or((None,"not_applicable"))};
        p.addresses.sort_by(|a,b|(&a.address,a.source,a.state,a.expiration).cmp(&(&b.address,b.source,b.state,b.expiration)));
        let addresses=p.addresses.iter().map(|a|json!({"address":a.address,"source":a.source,"state":a.state,"lease_expires_sec":a.expiration,"lease_time_quality":a.time_quality})).collect::<Vec<_>>();
        let interfaces=p.interfaces.iter().map(|n|json!({"name":n,"source":"arp","scope":scope(n,wan)})).collect::<Vec<_>>();
        devices.push(json!({"id":id,"mac":p.mac,"hostname":reported,"hostname_source":reported.as_ref().map(|_|"dhcp_lease"),"hostname_conflict":p.names.len()>1,
            "display_name":friendly,"identity":if reported.is_some(){"hostname_reported"}else{"unknown"},"addresses":addresses,"interfaces":interfaces,"presence":presence,
            "last_seen_sec":null,"lease_expires_sec":expires,"lease_time_quality":lease_quality}));
        nodes.push(json!({"id":id,"kind":"device","label":friendly,"presence":presence,"identity":if reported.is_some(){"hostname_reported"}else{"unknown"}}));
        for name in p.interfaces.iter().filter(|n|iface_names.contains(n.as_str())){
            links.push(json!({"from":format!("iface:{name}"),"to":id,"relation":"neighbor_cache","source":"arp_neighbor","state":"observed"}));
        }
    }
    json!({"schema_version":1,"availability":availability,"sample_age_sec":0,
        "sources":{"arp":arp_quality.label(),"dhcp":dhcp_quality.label(),"interfaces":interface_quality.label(),"wifi":"unavailable","ndm":"unavailable"},
        "devices":devices,"topology":{"nodes":nodes,"links":links}})
}
pub(super) struct DeviceCache{snapshot:Option<(Instant,String)>,seed:RandomState}
impl DeviceCache{
    pub fn new()->Self{Self{snapshot:None,seed:RandomState::new()}}
    pub fn clear(&mut self){self.snapshot=None;}
    pub fn expire_idle(&mut self){if self.snapshot.as_ref().is_some_and(|(at,_)|at.elapsed().as_secs()>STALE_SEC){self.clear();}}
    pub fn response(&mut self,root:&str,openwrt:bool,mode:&str)->String{
        let refresh=self.snapshot.as_ref().map_or(true,|(at,_)|at.elapsed().as_secs()>=TTL_SEC);
        if refresh{
            let now=SystemTime::now().duration_since(UNIX_EPOCH).map(|d|d.as_secs()).unwrap_or(0);
            let at=Instant::now();
            let route=read_source(&rooted(root,"/proc/net/route"),None);
            let wan=if route.quality==Quality::Ok{super::default_wan_from_routes(&route.body).0}else{None};
            let mut snapshot=collect_sources(root,openwrt,now,wan.as_deref(),&self.seed);
            snapshot.as_object_mut().expect("inventory object").remove("sample_age_sec");
            // Cache one compact serialized payload rather than cloning a large
            // serde_json tree on every authorized request. Age is overlaid below.
            self.snapshot=Some((at,snapshot.to_string()));
        }
        let (at,snapshot)=self.snapshot.as_ref().unwrap();let age=at.elapsed().as_secs();
        if age>STALE_SEC {
            // Never copy raw client observations into stale responses.
            return json!({"schema_version":1,"availability":"stale","sample_age_sec":age,"access_mode":mode,"sources":{"arp":"stale","dhcp":"stale","interfaces":"stale","wifi":"unavailable","ndm":"unavailable"},"devices":[],"topology":{"nodes":[],"links":[]}}).to_string();
        }
        use std::fmt::Write;
        let mut out=String::with_capacity(snapshot.len()+72);
        write!(&mut out,"{{\"sample_age_sec\":{age},\"access_mode\":{},",serde_json::json!(mode)).expect("string write");
        out.push_str(snapshot.strip_prefix('{').expect("inventory object"));out
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use std::time::Duration;
    const HEADER:&str="IP address       HW type     Flags       HW address            Mask     Device\n";
    fn fixture(name:&str)->PathBuf{
        let dir=std::env::temp_dir().join(format!("monitor-device-fixture-{name}-{}",std::process::id()));
        let _=fs::remove_dir_all(&dir);fs::create_dir_all(&dir).unwrap();dir
    }
    fn put(root:&Path,path:&str,data:&str){let p=root.join(path);fs::create_dir_all(p.parent().unwrap()).unwrap();fs::write(p,data).unwrap();}
    fn device<'a>(v:&'a Value,mac:&str)->&'a Value{v["devices"].as_array().unwrap().iter().find(|p|p["mac"]==mac).unwrap()}
    #[test] fn passive_inventory_merges_only_proven_observations(){
        let root=fixture("merge");
        let now=1_800_000_000;
        put(&root,"proc/net/arp",&format!("{HEADER}192.0.2.11 0x1 0x2 02:00:00:00:00:11 * br-test\n192.0.2.12 0x1 0x0 00:00:00:00:00:00 * br-test\n192.0.2.13 0x1 0x6 02:00:00:00:00:13 * uplink\n")); // synthetic fixture only
        put(&root,"tmp/dhcp.leases",&format!("{} 02:00:00:00:00:11 192.0.2.11 sample-phone *\n{} 02:00:00:00:00:14 192.0.2.14 sample-tablet *\n{} 02:00:00:00:00:15 192.0.2.15 expired-example *\n0 02:00:00:00:00:16 192.0.2.16 * *\n123 02:00:00:00:00:17 192.0.2.17 unknown-clock *\n",now+600,now+600,now-1)); // synthetic fixture only
        for n in ["br-test","uplink","eth-test"]{
            put(&root,&format!("sys/class/net/{n}/operstate"),"up");
            put(&root,&format!("sys/class/net/{n}/carrier"),"1");
        }
        std::os::unix::fs::symlink("../br-test",root.join("sys/class/net/eth-test/master")).unwrap();
        let seed=RandomState::new();let r=root.to_str().unwrap();
        let v=collect_sources(r,true,now,Some("uplink"),&seed);
        assert_eq!(v["availability"],"ok");assert_eq!(v["sources"]["wifi"],"unavailable");
        assert_eq!(v["devices"].as_array().unwrap().len(),5);
        let phone=device(&v,"02:00:00:00:00:11");assert_eq!(phone["hostname"],"sample-phone");assert_eq!(phone["identity"],"hostname_reported"); // synthetic fixture only
        assert_eq!(phone["addresses"].as_array().unwrap().len(),2);assert_eq!(phone["presence"],"neighbor_cached");assert!(phone["last_seen_sec"].is_null());
        let tablet=device(&v,"02:00:00:00:00:14");assert_eq!(tablet["presence"],"lease_only");assert_eq!(tablet["interfaces"],json!([])); // synthetic fixture only
        assert_eq!(device(&v,"02:00:00:00:00:13")["addresses"][0]["state"],"static_arp"); // synthetic fixture only
        assert_eq!(device(&v,"02:00:00:00:00:13")["interfaces"][0]["scope"],"default_route"); // synthetic fixture only
        assert_eq!(device(&v,"02:00:00:00:00:16")["lease_time_quality"],"infinite"); // synthetic fixture only
        assert_eq!(device(&v,"02:00:00:00:00:17")["lease_time_quality"],"unknown"); // synthetic fixture only
        assert!(device(&v,"02:00:00:00:00:17")["lease_expires_sec"].is_null()); // synthetic fixture only
        let links=v["topology"]["links"].as_array().unwrap();
        assert!(links.iter().any(|l|l["relation"]=="kernel_master"));
        assert_eq!(links.iter().filter(|l|l["relation"]=="neighbor_cache").count(),2);
        assert!(!links.iter().any(|l|l["to"]==tablet["id"]));
        assert!(!phone["id"].as_str().unwrap().contains("02:00"));
        let again=collect_sources(r,true,now,Some("uplink"),&seed);
        assert_eq!(phone["id"],device(&again,"02:00:00:00:00:11")["id"]); // synthetic fixture only
        let keen=collect_sources(r,false,now,None,&seed);
        assert_eq!(keen["sources"]["dhcp"],"unavailable");assert_eq!(keen["availability"],"partial");
        assert!(device(&keen,"02:00:00:00:00:11")["hostname"].is_null()); // synthetic fixture only
        let _=fs::remove_dir_all(root);
    }
    #[test] fn passive_inventory_conflicts_limits_and_unavailable(){
        let root=fixture("limit");let r=root.to_str().unwrap();let now=1_800_000_000;
        let seed=RandomState::new();let missing=collect_sources(r,true,now,None,&seed);
        assert_eq!(missing["availability"],"unavailable");assert_eq!(missing["devices"],json!([]));
        let mut lines=String::from(HEADER);
        for i in 1..=200{lines.push_str(&format!("192.0.2.{i} 0x1 0x2 02:00:00:00:01:{i:02x} * unknown\n"));}
        put(&root,"proc/net/arp",&lines);
        put(&root,"tmp/dhcp.leases",&format!("{} 02:00:00:00:01:01 192.0.2.1 reported-one *\n{} 02:00:00:00:01:01 192.0.2.2 reported-two *\n{} 02:00:00:00:01:02 192.0.2.2 <bad> *\n",now+1000,now+1000,now+1000)); // synthetic fixture only
        let v=collect_sources(r,true,now,None,&seed);assert_eq!(v["sources"]["arp"],"partial");assert_eq!(v["sources"]["dhcp"],"partial");
        assert_eq!(v["devices"].as_array().unwrap().len(),DEVICE_LIMIT);
        let p=device(&v,"02:00:00:00:01:01");assert_eq!(p["hostname_conflict"],true);assert!(p["hostname"].is_null());assert_eq!(p["display_name"],"Устройство без имени"); // synthetic fixture only
        assert_eq!(p["lease_time_quality"],"multiple");
        assert_eq!(v["topology"]["links"],json!([]));assert!(!v.to_string().contains("<bad>"));
        assert!(v.to_string().len()<512*1024);
        put(&root,"proc/net/arp",&format!("{HEADER}{}","x".repeat(SOURCE_LIMIT+300)));
        assert_eq!(collect_sources(r,true,now,None,&seed)["sources"]["arp"],"partial");
        // A synthetic symlink lease is refused (never follow it to arbitrary content).
        fs::remove_file(root.join("tmp/dhcp.leases")).unwrap();
        std::os::unix::fs::symlink("../proc/net/arp",root.join("tmp/dhcp.leases")).unwrap();
        assert_eq!(collect_sources(r,true,now,None,&seed)["sources"]["dhcp"],"unavailable");
        let _=fs::remove_dir_all(root);
    }
    #[test] fn passive_cache_age_and_purge(){
        let root=fixture("cache");let r=root.to_str().unwrap();
        put(&root,"proc/net/arp",&format!("{HEADER}192.0.2.41 0x1 0x2 02:00:00:00:00:41 * bridge\n")); // synthetic fixture only
        let mut cache=DeviceCache::new();let v:Value=serde_json::from_str(&cache.response(r,false,"authenticated")).unwrap();
        assert_eq!(v["devices"].as_array().unwrap().len(),1);
        assert_eq!(v["access_mode"],"authenticated");
        assert_eq!(serde_json::from_str::<Value>(&cache.response(r,false,"verified_lan")).unwrap()["access_mode"],"verified_lan");
        put(&root,"proc/net/arp",HEADER);
        assert_eq!(serde_json::from_str::<Value>(&cache.response(r,false,"authenticated")).unwrap()["devices"].as_array().unwrap().len(),1);
        cache.snapshot.as_mut().unwrap().0=Instant::now()-Duration::from_secs(TTL_SEC+1);
        assert_eq!(serde_json::from_str::<Value>(&cache.response(r,false,"authenticated")).unwrap()["devices"],json!([]));
        cache.snapshot.as_mut().unwrap().0=Instant::now()-Duration::from_secs(STALE_SEC+1);
        cache.expire_idle();assert!(cache.snapshot.is_none());
        cache.clear();assert!(cache.snapshot.is_none());
        let _=fs::remove_dir_all(root);
    }
}
