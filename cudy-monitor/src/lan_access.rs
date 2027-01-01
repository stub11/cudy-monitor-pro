//! C4 anonymous home-LAN trust proof. No forwarded identities, no network probe.
//! Two fixed local kernel address/route queries, bounded output and timeout.
use std::{fs,io::Read,net::{Ipv4Addr,SocketAddr},path::Path,process::Command,time::Duration};

#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct DirectLan {pub local:Ipv4Addr,pub listener_port:u16,pub peer:Ipv4Addr,pub iface:String,pub prefix:u8,pub network:Ipv4Addr,pub route_metric:u64,pub route_flags:u32}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum Access {Authenticated,AuthenticatedLan,VerifiedLan,LocalMaintenance,Denied}
impl Access {
    pub fn label(self)->&'static str{match self{Self::Authenticated|Self::AuthenticatedLan=>"authenticated",Self::VerifiedLan=>"verified_lan",Self::LocalMaintenance=>"local_maintenance",Self::Denied=>"denied"}}
    pub fn devices(self)->bool{matches!(self,Self::Authenticated|Self::AuthenticatedLan|Self::VerifiedLan)}
    pub fn local(self)->bool{matches!(self,Self::AuthenticatedLan|Self::VerifiedLan)}
}
fn auth_headers(req:&str,local:SocketAddr)->bool{
    let mut names=std::collections::BTreeSet::new();
    let mut host="";let mut origin="";let mut page_origin="";let mut fetch_site="";
    for line in req.lines().skip(1).take_while(|line|!line.is_empty()){
        let Some((name,value))=line.split_once(':')else{return false};
        if name.is_empty()||!name.bytes().all(|c|c.is_ascii_alphanumeric()||matches!(c,b'!'|b'#'|b'$'|b'%'|b'&'|b'\''|b'*'|b'+'|b'-'|b'.'|b'^'|b'_'|b'`'|b'|'|b'~')){return false}
        if value.bytes().any(|b|b<0x20&&b!=b'\t'||b==0x7f){return false}
        let name=name.to_ascii_lowercase();let value=value.trim();
        if value.is_empty()&&matches!(name.as_str(),"host"|"origin"|"x-monitor-page-origin"|"sec-fetch-site"){return false}
        if name.starts_with("x-forwarded-")||matches!(name.as_str(),"forwarded"|"x-forwarded"|"via"|"x-real-ip"|"cf-connecting-ip"|"true-client-ip"|"x-client-ip"|"x-original-forwarded-for"|"x-original-url"|"x-original-host"|"x-cluster-client-ip"|"x-proxyuser-ip"){return false}
        match name.as_str(){
            "host"|"origin"|"x-monitor-page-origin"|"sec-fetch-site"|"x-monitor-action"|"x-monitor-local-session"|"x-monitor-local-nonce"|"x-monitor-local-client"|"x-monitor-prepare-target"=>{if !names.insert(name.clone()){return false}},_=>{}
        }
        match name.as_str(){"host"=>host=value,"origin"=>origin=value,"x-monitor-page-origin"=>page_origin=value,"sec-fetch-site"=>fetch_site=value,_=>{}}
    }
    let expected=local.to_string();let plain=local.ip().to_string();
    if !(host==expected||(local.port()==80&&host==plain)){return false}
    let expected_origin=format!("http://{host}");
    (origin.is_empty()||origin==expected_origin)&&(page_origin.is_empty()||page_origin==expected_origin)&&matches!(fetch_site,""|"same-origin"|"none")
}
pub(super) fn strict_headers(req:&str,local:SocketAddr)->bool{auth_headers(req,local)}
pub(super) fn local_maintenance(req:&str,local:SocketAddr,peer:SocketAddr)->bool{
    local.ip().is_loopback()&&peer.ip().is_loopback()&&auth_headers(req,local)
}
fn valid_iface(s:&str)->bool{!s.is_empty()&&s.len()<=32&&s!="lo"&&s.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'|b'.'|b'@'))}
fn iface_from_ip(s:&str)->Option<&str>{
    // iproute2 appends @ifN for some stacked interfaces. Only strip its exact
    // numeric decoration; don't guess arbitrary virtual interface aliases.
    let name=if let Some((name,tail))=s.rsplit_once("@if"){if !tail.is_empty()&&tail.bytes().all(|b|b.is_ascii_digit()){name}else{s}}else{s};
    valid_iface(name).then_some(name)
}
fn mask(prefix:u8)->u32{if prefix==0{0}else{u32::MAX<<(32-prefix)}}
fn ip_num(ip:Ipv4Addr)->u32{u32::from(ip)}
fn same_net(a:Ipv4Addr,b:Ipv4Addr,prefix:u8)->bool{ip_num(a)&mask(prefix)==ip_num(b)&mask(prefix)}
fn usable_host(ip:Ipv4Addr,prefix:u8)->bool{let v=ip_num(ip);let m=mask(prefix);v&m!=v&&v|m!=u32::MAX}
fn local_iface(addresses:&str,local:Ipv4Addr)->Option<(String,u8)>{
    let mut matches=Vec::new();
    for line in addresses.lines().filter(|l|!l.trim().is_empty()){
        let f:Vec<_>=line.split_whitespace().collect();
        if f.len()<4||f[2]!="inet"{return None}
        if f[0].strip_suffix(':')?.parse::<u32>().ok()?==0{return None}
        let (addr,prefix)=f[3].split_once('/')?;
        let addr=addr.parse::<Ipv4Addr>().ok()?;let prefix=prefix.parse::<u8>().ok()?;
        if addr!=local{continue}
        let name=iface_from_ip(f[1])?;
        if f.iter().filter(|v|**v=="scope").count()!=1{return None}
        let scope=f.iter().position(|v|*v=="scope").and_then(|i|f.get(i+1)).copied()?;
        if !matches!(scope,"global"|"link")||!(1..=30).contains(&prefix)||!usable_host(local,prefix){return None}
        matches.push((name.to_string(),prefix));
    }
    if matches.len()==1{matches.pop()}else{None}
}
#[derive(Clone,Debug)] struct Route{iface:String,network:Ipv4Addr,gateway:Ipv4Addr,prefix:u8,metric:u64,flags:u32}
fn proc_ipv4(raw:&str)->Option<Ipv4Addr>{if raw.len()!=8{return None}let v=u32::from_str_radix(raw,16).ok()?;Some(Ipv4Addr::from(v.to_le_bytes()))}
fn routes(text:&str)->Option<Vec<Route>>{
    if !cfg!(target_endian="little"){return None}
    let mut lines=text.lines();let header=lines.next()?;
    if !header.starts_with("Iface")||!header.contains("Destination")||!header.contains("Mask"){return None}
    let mut out=Vec::new();
    for (i,line) in lines.filter(|x|!x.trim().is_empty()).enumerate(){
        if i>=256{return None}
        let f:Vec<_>=line.split_whitespace().collect();if f.len()<8{return None}
        let flags=u32::from_str_radix(f[3],16).ok()?;
        if flags&1==0{continue}
        // Unknown/loopback route names cannot accidentally become the LAN iface.
        if !valid_iface(f[0])&&f[0]!="lo"{return None}
        let network=proc_ipv4(f[1])?;let gateway=proc_ipv4(f[2])?;let m=ip_num(proc_ipv4(f[7])?);
        let prefix=m.leading_ones() as u8;if m!=mask(prefix)||ip_num(network)&m!=ip_num(network){return None}
        out.push(Route{iface:f[0].into(),network,gateway,prefix,metric:f[6].parse().ok()?,flags});
    }
    Some(out)
}
fn selected_route(text:&str,local:Ipv4Addr,peer:Ipv4Addr,iface:&str,prefix:u8)->Option<Route>{
    let routes=routes(text)?;
    // No interface with any active default uplink qualifies as trusted LAN.
    if routes.iter().any(|r|r.iface==iface&&r.prefix==0&&r.flags&0x200==0){return None}
    let mut candidates=routes.iter().filter(|r|same_net(r.network,peer,r.prefix)).collect::<Vec<_>>();
    candidates.sort_by_key(|r|(std::cmp::Reverse(r.prefix),r.metric));
    let best=candidates.first()?;
    if candidates.iter().skip(1).any(|r|r.prefix==best.prefix&&r.metric==best.metric&&(r.iface!=best.iface||r.gateway!=best.gateway||r.flags!=best.flags)){return None}
    (best.iface==iface&&best.gateway.is_unspecified()&&best.flags&0x200==0&&best.flags&2==0&&best.prefix==prefix&&same_net(best.network,local,prefix)).then(||(**best).clone())
}
fn route_lookup(text:&str,peer:Ipv4Addr,local:Ipv4Addr,iface:&str)->bool{
    let mut lines=text.lines().filter(|l|!l.trim().is_empty());let Some(line)=lines.next()else{return false};
    if lines.any(|l|!l.trim_start().starts_with("cache")){return false}
    let f:Vec<_>=line.split_whitespace().collect();if f.first().and_then(|x|x.parse::<Ipv4Addr>().ok())!=Some(peer)||f.contains(&"via"){return false}
    let dev=f.iter().position(|x|*x=="dev").and_then(|i|f.get(i+1)).copied();if dev!=Some(iface)||f.iter().filter(|x|**x=="dev").count()!=1{return false}
    let mut source_seen=false;
    for field in ["src","from"]{if f.iter().filter(|x|**x==field).count()>1{return false}if let Some(i)=f.iter().position(|x|*x==field){if f.get(i+1).and_then(|x|x.parse::<Ipv4Addr>().ok())!=Some(local){return false}source_seen=true}}
    source_seen
}
pub(super) fn verify_evidence(req:&str,local:SocketAddr,peer:SocketAddr,addresses:&str,route_table:&str,lookup:&str)->Option<DirectLan>{
    if !auth_headers(req,local){return None}
    let (SocketAddr::V4(local_socket),SocketAddr::V4(peer_socket))=(local,peer)else{return None};
    let local=*local_socket.ip();let peer=*peer_socket.ip();
    if !local.is_private()||!peer.is_private()||local==peer{return None}
    let (iface,prefix)=local_iface(addresses,local)?;
    if !same_net(local,peer,prefix)||!usable_host(peer,prefix)||!route_lookup(lookup,peer,local,&iface){return None}
    let route=selected_route(route_table,local,peer,&iface,prefix)?;
    Some(DirectLan{local,listener_port:local_socket.port(),peer,iface,prefix,network:route.network,route_metric:route.metric,route_flags:route.flags})
}
fn kernel_text(path:&str,limit:usize)->Option<String>{let f=fs::File::open(path).ok()?;let mut bytes=Vec::new();f.take((limit+1) as u64).read_to_end(&mut bytes).ok()?;if bytes.len()>limit{return None}String::from_utf8(bytes).ok()}
fn ip_path()->Option<&'static str>{["/sbin/ip","/bin/ip","/usr/sbin/ip","/usr/bin/ip","/opt/sbin/ip","/opt/bin/ip"].into_iter().find(|p|Path::new(p).is_file())}
fn bounded_ip(path:&str,args:&[&str])->Option<String>{
    let mut command=Command::new(path);command.args(args);
    String::from_utf8(crate::bounded_command::capture(command,Duration::from_millis(500),16384)?).ok()
}
pub(super) fn proof_unchanged(expected:Option<&DirectLan>,actual:Option<&DirectLan>)->bool{expected.is_some()&&expected==actual}
// Never turn kernel on-link evidence alone into an anonymous Home-LAN grant.
 // A trusted packaged firmware designation helper must also confirm the exact pair.
fn designated_home(proof:&DirectLan)->bool{
    let helper=if std::env::var("CUDY_MONITOR_NATIVE_APK").ok().as_deref()==Some("1"){"/usr/share/cudy-monitor-pro/detect-lan.sh"}else{"/opt/share/cudy-monitor/detect-lan.sh"};
    if !trusted_helper(Path::new(helper)){return false}
    let ip=proof.local.to_string();
    home_result_matches(proof,bounded_ip("/bin/sh",&[helper,"verify-home",&ip,&proof.iface]).as_deref())
 }
// Local provisioning only: fixed packaged helper, exact arguments, bounded
// process group and output. No path argument, write, bind change or API route.
fn provisioning_path(platform:&str)->Option<&'static str>{match platform{
    "native"=>Some("/usr/share/cudy-monitor-pro/detect-lan.sh"),
    "entware"=>Some("/opt/share/cudy-monitor/detect-lan.sh"),_=>None,
}}
fn canonical_private_ip(raw:&str)->Option<Ipv4Addr>{let ip=raw.parse::<Ipv4Addr>().ok()?;(ip.is_private()&&ip.to_string()==raw).then_some(ip)}
fn provisioning_result(command:Command,requested:Option<Ipv4Addr>,limit:Duration)->Option<Ipv4Addr>{
    let output=crate::bounded_command::capture(command,limit,32)?;
    let output=std::str::from_utf8(&output).ok()?.strip_suffix('\n')?;
    let ip=canonical_private_ip(output)?;
    if requested.is_some_and(|expected|ip!=expected){return None}Some(ip)
}
pub(super) fn provisioning_cli(platform:&str,requested:Option<&str>)->Option<Ipv4Addr>{
    let helper=provisioning_path(platform)?;
    // This CLI is deliberately admin-only, but does not mutate anything.
    let status=kernel_text("/proc/self/status",65536)?;
    if status.lines().find(|line|line.starts_with("Uid:"))?.split_whitespace().nth(2)!=Some("0"){return None}
    if !trusted_helper(Path::new(helper)){return None}
    let expected=match requested{Some(ip)=>Some(canonical_private_ip(ip)?),None=>None};
    let mut command=Command::new("/bin/sh");command.arg(helper);
    if let Some(ip)=expected{command.arg("validate-bounded").arg(ip.to_string());}else{command.arg("detect-bounded");}
    provisioning_result(command,expected,Duration::from_secs(3))
}
pub(super) fn trusted_helper(path:&Path)->bool{
    use std::os::unix::fs::MetadataExt;
    if !path.is_absolute(){return false}
    let Ok(meta)=fs::symlink_metadata(path)else{return false};
    if !meta.is_file()||meta.uid()!=0||meta.mode()&0o022!=0{return false}
    let Ok(real)=fs::canonicalize(path)else{return false};
    // Entware /opt may be a root-owned symlink to a mounted volume. Reject
    // writable ancestors in both the lexical and resolved paths, except a
    // root-owned sticky directory (existing root-owned child cannot be moved).
    for parent in path.ancestors().skip(1).chain(real.ancestors().skip(1)){
        let Ok(m)=fs::metadata(parent)else{return false};
        let Ok(link)=fs::symlink_metadata(parent)else{return false};
        if !m.is_dir()||m.uid()!=0||link.uid()!=0||(m.mode()&0o022!=0&&m.mode()&0o1000==0){return false}
    }
    true
}
fn home_result_matches(proof:&DirectLan,result:Option<&str>)->bool{
    result.is_some_and(|text|text==format!("{}\n",proof.local))
}
pub(super) fn verify_socket(req:&str,local:SocketAddr,peer:SocketAddr)->Option<DirectLan>{
    if !auth_headers(req,local){return None}
    let (SocketAddr::V4(l),SocketAddr::V4(p))=(local,peer)else{return None};
    if !l.ip().is_private()||!p.ip().is_private()||l.ip()==p.ip(){return None}
    let path=ip_path()?;let addresses=bounded_ip(path,&["-4","-o","addr","show"])?;
    let route_table=kernel_text("/proc/net/route",65536)?;
    let local_ip=l.ip().to_string();let peer_ip=p.ip().to_string();
    // Kernel FIB lookup only; no packet sent, no DNS lookup, no remote access.
    let lookup=bounded_ip(path,&["-4","route","get",&peer_ip,"from",&local_ip])?;
    let proof=verify_evidence(req,local,peer,&addresses,&route_table,&lookup)?;
    designated_home(&proof).then_some(proof)
}

#[cfg(test)]
mod tests{
 use super::*;
 use std::time::Instant;
 // Generated fixture-only RFC1918 addresses are needed to exercise the real
 // private-subnet predicate. They are not a captured router address or a guard exception.
 fn example(n:u8)->Ipv4Addr{Ipv4Addr::new(10,99,40,n)}
 fn uplink(n:u8)->Ipv4Addr{Ipv4Addr::new(10,100,1,n)}
 fn listen()->SocketAddr{SocketAddr::from((example(1),8237))}
 fn client()->SocketAddr{SocketAddr::from((example(20),50000))}
 fn hex(ip:Ipv4Addr)->String{format!("{:08X}",u32::from_le_bytes(ip.octets()))}
 fn addresses()->String{format!("2: br-home inet {}/24 brd {} scope global br-home\n3: uplink inet {}/24 scope global uplink\n",example(1),example(255),uplink(2))}
 fn route_table()->String{format!("Iface Destination Gateway Flags RefCnt Use Metric Mask MTU Window IRTT\nbr-home {} 00000000 0001 0 0 0 00FFFFFF 0 0 0\nuplink 00000000 {} 0003 0 0 100 00000000 0 0 0\n",hex(example(0)),hex(uplink(1)))}
 fn lookup()->String{format!("{} from {} dev br-home uid 0\n    cache\n",example(20),example(1))}
 fn request(extra:&str)->String{format!("GET /api/devices HTTP/1.1\r\nHost: {}\r\nSec-Fetch-Site: same-origin\r\n{extra}\r\n",listen())}
 #[test] fn provisioning_output_and_path_are_exact(){
    assert_eq!(provisioning_path("native"),Some("/usr/share/cudy-monitor-pro/detect-lan.sh"));
    assert_eq!(provisioning_path("entware"),Some("/opt/share/cudy-monitor/detect-lan.sh"));
    for invalid in ["/tmp/evil","other","native/../entware",""]{assert!(provisioning_path(invalid).is_none());assert!(provisioning_cli(invalid,None).is_none());}
    let run=|text:&str,requested:Option<Ipv4Addr>|{let mut command=Command::new("/bin/sh");command.args(["-c","printf '%s' \"$1\"","fixture",text]);provisioning_result(command,requested,Duration::from_secs(1))};
    let ip=example(1);let good=format!("{ip}\n");
    assert_eq!(run(&good,None),Some(ip));assert_eq!(run(&good,Some(ip)),Some(ip));assert_eq!(run(&good,Some(example(2))),None);
    for bad in ["127.0.0.1\n","192.0.2.1\n","", "x\n", &format!("{ip}"), &format!("{ip}\nnoise\n"),&format!("{ip}\n\n"), &"x".repeat(33)]{assert_eq!(run(bad,None),None);}
 }
 #[test] fn provisioning_timeout_cancels_descendant(){
    let marker=std::env::temp_dir().join(format!("monitor-provision-child-{}",std::process::id()));let _=std::fs::remove_file(&marker);
    let mut command=Command::new("/bin/sh");command.args(["-c","(sleep 0.4; touch \"$1\") & wait","fixture"]).arg(&marker);
    let started=Instant::now();assert_eq!(provisioning_result(command,None,Duration::from_millis(100)),None);assert!(started.elapsed()<Duration::from_secs(1));
    std::thread::sleep(Duration::from_millis(450));assert!(!marker.exists());
 }
 #[test] fn bounded_local_command_reads_while_running_and_cancels_descendants(){
    let normal=Instant::now();assert_eq!(bounded_ip("/bin/sh",&["-c","printf 'ok\\n'"]).as_deref(),Some("ok\n"));
    eprintln!("small local command elapsed {} ms",normal.elapsed().as_millis());
    assert!(bounded_ip("/bin/sh",&["-c","head -c 17000 /dev/zero"]).is_none());
    // Parent exits but descendant retains stdout; old implementation blocked
    // in read_to_end and killed only the already exited shell. No network use.
    let path=std::env::temp_dir().join(format!("monitor-proof-child-{}",std::process::id()));
    assert!(!path.exists());let marker=path.to_str().unwrap();let start=Instant::now();
    assert!(bounded_ip("/bin/sh",&["-c","(sleep 1; printf escaped > \"$1\") &", "fixture",marker]).is_none());
    let elapsed=start.elapsed();eprintln!("group timeout elapsed {} ms",elapsed.as_millis());
    assert!(elapsed<Duration::from_millis(950));std::thread::sleep(Duration::from_millis(650));
    assert!(!path.exists(),"timed-out descendant must not survive and write marker");
 }
 #[test] fn on_link_alone_is_not_home_designation(){
    let home=example(1); let guest=Ipv4Addr::new(10,99,41,1); let guest_peer=Ipv4Addr::new(10,99,41,20);
    let local=SocketAddr::from((guest,8237)); let peer=SocketAddr::from((guest_peer,50000));
    let request=format!("GET /api/devices HTTP/1.1\r\nHost: {local}\r\n\r\n");
    let addresses=format!("3: br-guest inet {guest}/24 scope global br-guest\n");
    let routes=format!("Iface Destination Gateway Flags RefCnt Use Metric Mask MTU Window IRTT\nbr-guest {} 00000000 0001 0 0 0 00FFFFFF 0 0 0\n",hex(Ipv4Addr::new(10,99,41,0)));
    let lookup=format!("{guest_peer} from {guest} dev br-guest");
    let proof=verify_evidence(&request,local,peer,&addresses,&routes,&lookup).unwrap();
    assert_eq!(proof.iface,"br-guest");
    assert!(!home_result_matches(&proof,None));
    assert!(!home_result_matches(&proof,Some(&format!("{home}\n"))));
    assert!(!home_result_matches(&proof,Some(&format!("{guest}\nextra\n"))));
 }
 #[test] fn exact_verified_local_predicate_and_guest_rejection(){
  let local=listen();let peer=client();let req=request("");let addr=addresses();let routes=route_table();let lookup=lookup();
  let p=verify_evidence(&req,local,peer,&addr,&routes,&lookup).unwrap();assert_eq!(p.iface,"br-home");assert_eq!(p.prefix,24);
  assert!(verify_evidence(&req,local,SocketAddr::from((Ipv4Addr::new(10,99,41,20),50000)),&addr,&routes,&lookup).is_none());
  assert!(verify_evidence(&req,local,"192.0.2.20:50000".parse().unwrap(),&addr,&routes,&lookup).is_none());
  assert!(verify_evidence(&req,local,"[2001:db8::20]:50000".parse().unwrap(),&addr,&routes,&lookup).is_none());
  assert!(verify_evidence(&req,local,peer,"",&routes,&lookup).is_none());
  assert!(verify_evidence(&req,local,peer,&format!("{addr}4: other inet {}/24 scope global other\n",example(1)),&routes,&lookup).is_none());
  assert!(verify_evidence(&req,local,peer,&addr,&format!("{routes}br-home 00000000 {} 0003 0 0 200 00000000 0 0 0\n",hex(uplink(1))),&lookup).is_none());
  assert!(verify_evidence(&req,local,peer,&addr,&format!("{routes}guest {} 00000000 0001 0 0 0 00FFFFFF 0 0 0\n",hex(example(0))),&lookup).is_none());
  assert!(verify_evidence(&req,local,peer,&addr,&routes,&format!("{} via {} from {} dev br-home",example(20),example(2),example(1))).is_none());
  assert!(verify_evidence(&req,local,peer,&addr,&routes,&format!("{} from {} from {} dev br-home",example(20),example(1),example(2))).is_none());
 }
 #[test] fn synthetic_verified_lan_sessions_both_modes(){
  let local=listen();let peer=client();let req=request("");
  let p=verify_evidence(&req,local,peer,&addresses(),&route_table(),&lookup()).unwrap();
  let now=Instant::now();let mut registry=crate::local_actions::Registry::new();
  for key in [None,Some("synthetic-auth-key")]{
    let session=registry.issue(&p,key,now).unwrap();let target="/api/service/d2k/restart";
    let nonce=registry.prepare(&p,key,&session,target,"exact synthetic D2K binding".into(),now).unwrap();
    assert_eq!(registry.consume(&p,key,&session,&nonce,target,now).as_deref(),Some("exact synthetic D2K binding"));
    assert!(registry.consume(&p,key,&session,&nonce,target,now).is_none());
  }
  assert!(Access::VerifiedLan.local());assert!(Access::AuthenticatedLan.local());assert!(!Access::Authenticated.local());
  assert!(Access::VerifiedLan.devices());assert!(!Access::LocalMaintenance.devices());
 }
 #[test] fn final_dispatch_rejects_changed_route_and_consumed_nonce_cannot_replay(){
  let local=listen();let peer=client();let req=request("");let addr=addresses();let routes=route_table();let lookup=lookup();
  let original=verify_evidence(&req,local,peer,&addr,&routes,&lookup).unwrap();
  let changed_routes=routes.replace("0001 0 0 0 00FFFFFF","0001 0 0 5 00FFFFFF");
  let changed=verify_evidence(&req,local,peer,&addr,&changed_routes,&lookup).unwrap();
  assert_ne!(original,changed);assert!(!proof_unchanged(Some(&original),Some(&changed)));
  let now=Instant::now();let mut registry=crate::local_actions::Registry::new();
  let session=registry.issue(&original,None,now).unwrap();let target="/api/service/d2k/restart";
  let nonce=registry.prepare(&original,None,&session,target,"exact synthetic action".into(),now).unwrap();
  // Dispatch uses the consumed original proof, not merely any valid LAN proof.
  assert!(registry.consume(&original,None,&session,&nonce,target,now).is_some());
  assert!(!proof_unchanged(Some(&original),Some(&changed)));
  assert!(registry.consume(&original,None,&session,&nonce,target,now).is_none());
 }
 #[test] fn proxy_cross_origin_and_spoof_rejected(){
  let local=listen();let peer=client();let addr=addresses();let routes=route_table();let lookup=lookup();
  let forwarded=format!("X-Forwarded-For: {}\r\n",example(20));let proxy=format!("Forwarded: for={}\r\n",example(20));let duplicate=format!("Host: {}\r\n",listen());let continuation=format!(" Origin: http://{}\r\n",listen());
  for extra in [forwarded.as_str(),proxy.as_str(),"Via: proxy\r\n","Origin: http://evil.invalid\r\n",duplicate.as_str(),"X-Forwarded-For : forged\r\n","X-Forwarded: forged\r\n","Origin: \r\n","X-Monitor-Page-Origin: \r\n",continuation.as_str()]{assert!(verify_evidence(&request(extra),local,peer,&addr,&routes,&lookup).is_none());}
  assert!(verify_evidence(&request(&format!("Origin: http://{}\r\n",listen())),local,peer,&addr,&routes,&lookup).is_some());
  assert!(verify_evidence(&request("").replace("same-origin","cross-site"),local,peer,&addr,&routes,&lookup).is_none());
  assert!(verify_evidence(&request("").replace(&format!("Host: {}",listen()),"Host: rebinding.invalid"),local,peer,&addr,&routes,&lookup).is_none());
  let lo="127.0.0.1:8237".parse().unwrap();let lp="127.0.0.1:50000".parse().unwrap();
  let r="GET /api/status HTTP/1.1\r\nHost: 127.0.0.1:8237\r\n\r\n";
  assert!(local_maintenance(r,lo,lp));assert!(verify_evidence(r,lo,lp,&addr,&routes,&lookup).is_none());
 }
}
