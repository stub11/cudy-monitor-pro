//! C4 verified-LAN local CSRF sessions and one-use action-bound confirmations.
//! No persistent keys, user-config enable switch, arbitrary routes or shell input.
use crate::lan_access::DirectLan;
use std::{collections::hash_map::RandomState,hash::{BuildHasher,Hash,Hasher},fs,io::Read,time::{Duration,Instant}};
const MAX_SESSIONS:usize=32;
const MAX_PER_PEER:usize=4;
pub(super) const SESSION_SEC:u64=600;
pub(super) const NONCE_SEC:u64=30;
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) enum Target {AuthEnable,AuthDisable,UpdateApply{version:String},UpdateRollback{current:String,previous:String},Service{ id:String,verb:String },Bulk{verb:String,ids:Vec<String>}}
fn valid_id(id:&str)->bool{!id.is_empty()&&id.len()<=80&&id.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'))}
impl Target {
    pub fn parse(raw:&str)->Option<Self>{
        if raw.len()>1800||!raw.bytes().all(|c|c.is_ascii_graphic()){return None}
        match raw{
            "/api/auth/enable"=>return Some(Self::AuthEnable),
            "/api/auth/disable"=>return Some(Self::AuthDisable),
            _=>{}
        }
        if let Some(version)=raw.strip_prefix("/api/update/apply?version="){
            crate::signed_update::version(version)?;return Some(Self::UpdateApply{version:version.into()});
        }
        if let Some(query)=raw.strip_prefix("/api/update/rollback?current="){
            let (current,previous)=query.split_once("&previous=")?;
            if crate::signed_update::version(previous)?>=crate::signed_update::version(current)?{return None}
            return Some(Self::UpdateRollback{current:current.into(),previous:previous.into()});
        }
        if let Some(rest)=raw.strip_prefix("/api/services/bulk/"){
            let (verb,query)=rest.split_once('?')?;let (value,raw_ids)=query.strip_prefix("confirm=")?.split_once("&ids=")?;
            if !matches!(verb,"start"|"stop"|"restart")||value.is_empty()||!value.bytes().all(|b|b.is_ascii_digit()){return None}
            let confirm=value.parse::<usize>().ok()?;
            if !(1..=20).contains(&confirm)||value!=confirm.to_string(){return None}
            let ids=raw_ids.split(',').map(str::to_owned).collect::<Vec<_>>();
            // Exactly the IDs displayed before confirmation, canonical raw
            // ASCII (no alternate percent encodings, order or duplicates).
            if ids.len()!=confirm||ids.iter().any(|id|!valid_id(id))||ids.windows(2).any(|p|p[0]>=p[1]){return None}
            return Some(Self::Bulk{verb:verb.into(),ids});
        }
        let (id,verb)=raw.strip_prefix("/api/service/")?.split_once('/')?;
        if !valid_id(id)||!matches!(verb,"start"|"stop"|"restart"|"enable"|"disable"){return None}
        Some(Self::Service{id:id.into(),verb:verb.into()})
    }
    pub fn action(&self)->String{match self{Self::AuthEnable=>"auth-enable".into(),Self::AuthDisable=>"auth-disable".into(),Self::UpdateApply{..}=>"apply".into(),Self::UpdateRollback{..}=>"rollback".into(),Self::Service{verb,..}=>verb.clone(),Self::Bulk{verb,..}=>format!("bulk-{verb}")}}
}
struct Pending{token:String,target:Target,raw:String,binding:String,expires:Instant}
struct Session{token:String,proof:DirectLan,auth_binding:Option<u64>,expires:Instant,pending:Option<Pending>}
pub(super) struct Registry{sessions:Vec<Session>,seed:RandomState}
fn token()->Option<String>{let mut bytes=[0u8;32];fs::File::open("/dev/urandom").ok()?.read_exact(&mut bytes).ok()?;Some(bytes.iter().map(|b|format!("{b:02x}")).collect())}
fn token_shape(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_hexdigit())}
fn equal(a:&str,b:&str)->bool{crate::constant_time_match(a.as_bytes(),b.as_bytes())}
impl Registry{
    pub fn new()->Self{Self{sessions:Vec::new(),seed:RandomState::new()}}
    pub fn clear(&mut self){self.sessions.clear();}
    pub fn expire(&mut self,now:Instant){self.sessions.retain(|s|s.expires>now);for s in &mut self.sessions{if s.pending.as_ref().is_some_and(|p|p.expires<=now){s.pending=None;}}}
    fn auth_binding(&self,key:Option<&str>)->Option<u64>{key.map(|key|{let mut h=self.seed.build_hasher();key.hash(&mut h);h.finish()})}
    fn session(&mut self,proof:&DirectLan,key:Option<&str>,token:&str,now:Instant)->Option<&mut Session>{
        self.expire(now);if !token_shape(token){return None}
        let binding=self.auth_binding(key);
        self.sessions.iter_mut().find(|s|s.proof==*proof&&s.auth_binding==binding&&equal(&s.token,token))
    }
    pub fn valid(&mut self,proof:&DirectLan,key:Option<&str>,session:&str,now:Instant)->bool{self.session(proof,key,session,now).is_some()}
    pub fn issue(&mut self,proof:&DirectLan,key:Option<&str>,now:Instant)->Option<String>{
        self.expire(now);
        // Bound memory. Evict only the oldest session from the same peer when
        // that peer reloads several tabs; never evict another client's session.
        if self.sessions.iter().filter(|s|s.proof.peer==proof.peer).count()>=MAX_PER_PEER{
            let i=self.sessions.iter().enumerate().filter(|(_,s)|s.proof.peer==proof.peer).min_by_key(|(_,s)|s.expires).map(|(i,_)|i)?;
            self.sessions.remove(i);
        }
        if self.sessions.len()>=MAX_SESSIONS{return None}
        let value=token()?;let auth_binding=self.auth_binding(key);
        self.sessions.push(Session{token:value.clone(),proof:proof.clone(),auth_binding,expires:now+Duration::from_secs(SESSION_SEC),pending:None});Some(value)
    }
    pub fn prepare(&mut self,proof:&DirectLan,key:Option<&str>,session:&str,raw:&str,binding:String,now:Instant)->Option<String>{
        let target=Target::parse(raw)?;if binding.len()>8192{return None}
        let s=self.session(proof,key,session,now)?;
        let value=token()?;s.pending=Some(Pending{token:value.clone(),target,raw:raw.to_owned(),binding,expires:now+Duration::from_secs(NONCE_SEC)});Some(value)
    }
    pub fn burn(&mut self,session:&str,nonce:&str,now:Instant){
        self.expire(now);if !token_shape(session)||!token_shape(nonce){return}
        if let Some(s)=self.sessions.iter_mut().find(|s|equal(&s.token,session)){
            if s.pending.as_ref().is_some_and(|p|equal(&p.token,nonce)){s.pending=None;}
        }
    }
    pub fn consume(&mut self,proof:&DirectLan,key:Option<&str>,session:&str,nonce:&str,raw:&str,now:Instant)->Option<String>{
        self.expire(now);
        if !token_shape(session)||!token_shape(nonce){return None}
        let auth_binding=self.auth_binding(key);
        let s=self.sessions.iter_mut().find(|s|equal(&s.token,session))?;
        if !s.pending.as_ref().is_some_and(|p|equal(&p.token,nonce)){return None}
        // Possession of both exact random tokens can only burn the pending
        // action, never authorize it with a different context or target.
        let p=s.pending.take()?;
        let target=Target::parse(raw)?;
        if s.proof!=*proof||s.auth_binding!=auth_binding||p.expires<=now||p.target!=target||p.raw!=raw{return None}Some(p.binding)
    }

}
#[cfg(test)]
mod tests{
 use super::*;
 fn proof()->DirectLan{DirectLan{local:std::net::Ipv4Addr::new(10,99,40,1),listener_port:8237,peer:std::net::Ipv4Addr::new(10,99,40,20),iface:"br-home".into(),prefix:24,network:std::net::Ipv4Addr::new(10,99,40,0),route_metric:0,route_flags:1}}
 #[test] fn exact_nonce_session_binding_expiry_replay(){
  let now=Instant::now();let p=proof();let mut r=Registry::new();let session=r.issue(&p,None,now).unwrap();
  let a="/api/service/sample/restart";let b="/api/service/sample/stop";
  let n=r.prepare(&p,None,&session,a,"service-set-a".into(),now).unwrap();
  assert!(r.consume(&p,None,&session,&n,b,now).is_none());assert!(r.consume(&p,None,&session,&n,a,now).is_none());
  let n=r.prepare(&p,None,&session,a,"service-set-a".into(),now).unwrap();
  let mut other=p.clone();other.peer=std::net::Ipv4Addr::new(10,99,40,21);
  assert!(r.consume(&other,None,&session,&n,a,now).is_none());assert!(r.consume(&p,None,&session,&n,a,now).is_none());
  let n=r.prepare(&p,None,&session,a,"service-set-a".into(),now).unwrap();
  assert!(r.consume(&p,Some("changed-key"),&session,&n,a,now).is_none());assert!(r.consume(&p,None,&session,&n,a,now).is_none());
  let n=r.prepare(&p,None,&session,a,"service-set-a".into(),now).unwrap();
  assert_eq!(r.consume(&p,None,&session,&n,a,now).as_deref(),Some("service-set-a"));
  assert!(r.consume(&p,None,&session,&n,a,now).is_none());
  let expired=r.prepare(&p,None,&session,a,"x".into(),now).unwrap();assert!(r.consume(&p,None,&session,&expired,a,now+Duration::from_secs(NONCE_SEC+1)).is_none());
  assert!(r.prepare(&p,None,&session,a,"x".into(),now+Duration::from_secs(SESSION_SEC+1)).is_none());
  let auth=r.issue(&p,Some("key-a"),now).unwrap();let n=r.prepare(&p,Some("key-a"),&auth,"/api/auth/disable","auth".into(),now).unwrap();
  assert!(r.consume(&p,Some("key-b"),&auth,&n,"/api/auth/disable",now).is_none());
  r.clear();assert!(r.consume(&p,Some("key-a"),&auth,&n,"/api/auth/disable",now).is_none());
 }
 #[test] fn concurrent_replay_and_listener_interface_binding(){
  let now=Instant::now();let p=proof();let mut registry=Registry::new();
  let session=registry.issue(&p,None,now).unwrap();let target="/api/service/sample/stop";
  let nonce=registry.prepare(&p,None,&session,target,"exact".into(),now).unwrap();
  let mut moved=p.clone();moved.iface="different-interface".into();
  assert!(registry.consume(&moved,None,&session,&nonce,target,now).is_none());assert!(registry.consume(&p,None,&session,&nonce,target,now).is_none());
  let nonce=registry.prepare(&p,None,&session,target,"exact".into(),now).unwrap();
  moved=p.clone();moved.local=std::net::Ipv4Addr::new(10,99,40,2);
  assert!(registry.consume(&moved,None,&session,&nonce,target,now).is_none());assert!(registry.consume(&p,None,&session,&nonce,target,now).is_none());
  let nonce=registry.prepare(&p,None,&session,target,"exact".into(),now).unwrap();
  moved=p.clone();moved.listener_port=8238;
  assert!(registry.consume(&moved,None,&session,&nonce,target,now).is_none());assert!(registry.consume(&p,None,&session,&nonce,target,now).is_none());
  let nonce=registry.prepare(&p,None,&session,target,"exact".into(),now).unwrap();
  registry.burn(&session,&nonce,now);assert!(registry.consume(&p,None,&session,&nonce,target,now).is_none());
  let nonce=registry.prepare(&p,None,&session,target,"exact".into(),now).unwrap();
  let shared=std::sync::Arc::new(std::sync::Mutex::new(registry));
  let threads=(0..4).map(|_|{let shared=shared.clone();let p=p.clone();let session=session.clone();let nonce=nonce.clone();
   std::thread::spawn(move||shared.lock().unwrap().consume(&p,None,&session,&nonce,target,now).is_some())
  }).collect::<Vec<_>>();
  assert_eq!(threads.into_iter().map(|t|t.join().unwrap() as usize).sum::<usize>(),1);
 }
 #[test] fn exact_targets_and_bounds(){
  assert_eq!(Target::parse("/api/services/bulk/stop?confirm=3&ids=a,b,c").unwrap().action(),"bulk-stop");
  for bad in ["/api/packages/remove","/api/service/a/stop?x=1","/api/service/../stop","/api/service/a%2Fb/stop","/api/services/bulk/stop?confirm=3&x=1","/api/services/bulk/stop?confirm=0","/api/services/bulk/stop?confirm=1","/api/services/bulk/stop?confirm=2&ids=b,a","/api/services/bulk/stop?confirm=2&ids=a,a","/api/services/bulk/stop?confirm=2&ids=a%2Cb","/api/services/bulk/stop?confirm=1&ids=a&ids=b","/api/services/bulk/stop?confirm=01&ids=a","/api/services/bulk/stop?confirm=2&ids=a","/api/services/bulk/stop?confirm=1&ids=a&x=1","/api/update/apply?x=1"]{assert!(Target::parse(bad).is_none());}
  let now=Instant::now();let p=proof();let mut registry=Registry::new();let session=registry.issue(&p,None,now).unwrap();
  let original="/api/services/bulk/stop?confirm=2&ids=a,b";let substitute="/api/services/bulk/stop?confirm=2&ids=a,c";
  let nonce=registry.prepare(&p,None,&session,original,"exact bindings".into(),now).unwrap();
  assert!(registry.consume(&p,None,&session,&nonce,substitute,now).is_none());
  assert!(registry.consume(&p,None,&session,&nonce,original,now).is_none());
  let update_a="/api/update/apply?version=1.3.1";let update_b="/api/update/apply?version=1.3.2";
  assert_eq!(Target::parse(update_a).unwrap().action(),"apply");assert!(Target::parse("/api/update/apply").is_none());assert!(Target::parse("/api/update/apply?version=1.3.1&x=1").is_none());
  let nonce=registry.prepare(&p,None,&session,update_a,"verified signed target".into(),now).unwrap();assert!(registry.consume(&p,None,&session,&nonce,update_b,now).is_none());assert!(registry.consume(&p,None,&session,&nonce,update_a,now).is_none());
  let rollback_a="/api/update/rollback?current=1.3.2&previous=1.3.1";let rollback_b="/api/update/rollback?current=1.3.2&previous=1.3.0";
  assert_eq!(Target::parse(rollback_a).unwrap().action(),"rollback");
  for bad in ["/api/update/rollback","/api/update/rollback?previous=1.3.1&current=1.3.2","/api/update/rollback?current=1.3.2&previous=1.3.2","/api/update/rollback?current=1.3.2&previous=1.3.3","/api/update/rollback?current=1.3.2&previous=1.3.1&x=1","/api/update/rollback?current=1.03.2&previous=1.3.1"]{assert!(Target::parse(bad).is_none());}
  let nonce=registry.prepare(&p,None,&session,rollback_a,"exact signed rollback pair".into(),now).unwrap();assert!(registry.consume(&p,None,&session,&nonce,rollback_b,now).is_none());assert!(registry.consume(&p,None,&session,&nonce,rollback_a,now).is_none());
  let now=Instant::now();let p=proof();let mut r=Registry::new();
  for _ in 0..10{r.issue(&p,None,now).unwrap();}assert_eq!(r.sessions.len(),MAX_PER_PEER);
  for n in 21..=60{let mut other=p.clone();other.peer=std::net::Ipv4Addr::new(10,99,40,n);let _=r.issue(&other,None,now);}
  assert_eq!(r.sessions.len(),MAX_SESSIONS);r.expire(now+Duration::from_secs(SESSION_SEC+1));assert!(r.sessions.is_empty());
 }
}
