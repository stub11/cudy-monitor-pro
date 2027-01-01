//! Signed standalone update capability and exact target preflight. Native APK
//! stays blocked until its own verified signed contract exists. No remote
//! URLs or user-selected script paths; apply target is a canonical semver.
use std::{fs,io::{Read,Write,Seek,SeekFrom},os::unix::fs::{MetadataExt,OpenOptionsExt},path::{Path,PathBuf},process::{Command,Stdio},time::Duration};
const PROTOCOL:&str="monitor-signed-inbox-v1";
const SCRIPT:&str="/opt/share/cudy-monitor/update.sh";
const MARKER:&str="/opt/share/cudy-monitor/update.protocol";
#[derive(Clone,Debug,PartialEq,Eq)]pub(super) struct Context{pub script:PathBuf,pub marker:PathBuf}
pub(super) fn version(value:&str)->Option<(u64,u64,u64)>{
 let mut parts=value.split('.');let part=|p:Option<&str>|{let p=p?;let n=p.parse::<u64>().ok()?;(p==n.to_string()).then_some(n)};
 let v=(part(parts.next())?,part(parts.next())?,part(parts.next())?);parts.next().is_none().then_some(v)
}
fn read_small(path:&Path,limit:usize)->Option<Vec<u8>>{let f=fs::File::open(path).ok()?;let mut data=Vec::new();f.take((limit+1) as u64).read_to_end(&mut data).ok()?;(data.len()<=limit).then_some(data)}
fn fixture_file(path:&Path,root:&Path)->bool{
 use std::os::unix::fs::MetadataExt;
 // A debug-only, explicit loopback synthetic fixture is the only alternate
 // path. Never activate on physical/LAN bind or production release builds.
 if !cfg!(debug_assertions)||!path.starts_with(root){return false}
 let Ok(root_meta)=fs::metadata(root)else{return false};let Ok(meta)=fs::symlink_metadata(path)else{return false};
 meta.is_file()&&meta.uid()==root_meta.uid()&&meta.mode()&0o022==0&&fs::canonicalize(path).ok().is_some_and(|p|fs::canonicalize(root).ok().is_some_and(|r|p.starts_with(r)))
}
pub(super) fn ready()->Option<Context>{
 if std::env::var("CUDY_MONITOR_NATIVE_APK").ok().as_deref()==Some("1"){return None}
 let script=PathBuf::from(super::telemetry_path(SCRIPT));let marker=PathBuf::from(super::telemetry_path(MARKER));
 let fixture=script!=Path::new(SCRIPT);
 if fixture{
  let root=PathBuf::from(std::env::var("CUDY_MONITOR_TELEMETRY_FIXTURE").ok()?);
  if !fixture_file(&script,&root)||!fixture_file(&marker,&root){return None}
 }else if !super::lan_access::trusted_helper(&script)||!super::lan_access::trusted_helper(&marker){return None}
 if read_small(&marker,64)?.as_slice()!=format!("{PROTOCOL}\n").as_bytes(){return None}
 // The marker is derived only after signed installer verification. Also
 // require the installed script itself advertise the same protocol; a stale
 // receipt next to a legacy updater must not enable an update button.
 let data=read_small(&script,128*1024)?;if !data.windows(PROTOCOL.len()).any(|x|x==PROTOCOL.as_bytes()){return None}
 Some(Context{script,marker})
}
#[derive(Clone,Debug,PartialEq,Eq)]struct Stamp{dev:u64,ino:u64,len:u64,mtime:i64,mtime_nsec:i64,mode:u32,uid:u32}
impl Stamp{fn from(m:&fs::Metadata)->Self{Self{dev:m.dev(),ino:m.ino(),len:m.len(),mtime:m.mtime(),mtime_nsec:m.mtime_nsec(),mode:m.mode(),uid:m.uid()}}
 fn at(path:&Path)->Option<Self>{Some(Self::from(&fs::symlink_metadata(path).ok()?))}}
pub(super) struct Snapshot{context:Context,script_stamp:Stamp,marker_stamp:Stamp,bytes:Vec<u8>}
impl Snapshot{
 pub(super) fn binding(&self)->String{format!("{:?}:{:?}",self.script_stamp,self.marker_stamp)}
 pub(super) fn still_current(&self)->bool{ready().as_ref()==Some(&self.context)&&Stamp::at(&self.context.script).as_ref()==Some(&self.script_stamp)&&Stamp::at(&self.context.marker).as_ref()==Some(&self.marker_stamp)}
 // Snapshot is copied to a private 0600 temporary inode in the trusted
 // directory and unlinked BEFORE execution. The descriptor, not a mutable
 // pathname, becomes the shell's stdin. No script-path race or stale file.
 fn stdin(&self)->Option<fs::File>{
  let parent=self.context.script.parent()?;let mut random=[0u8;16];fs::File::open("/dev/urandom").ok()?.read_exact(&mut random).ok()?;
  let name=random.iter().map(|b|format!("{b:02x}")).collect::<String>();let temp=parent.join(format!(".monitor-updater-{name}"));
  let mut file=fs::OpenOptions::new().read(true).write(true).create_new(true).mode(0o600).open(&temp).ok()?;
  fs::remove_file(&temp).ok()?;file.write_all(&self.bytes).ok()?;file.seek(SeekFrom::Start(0)).ok()?;Some(file)
 }
 fn run(&self,arg:&str,limit:Duration)->Option<String>{
  let mut cmd=Command::new("/bin/sh");cmd.args(["-s","--",arg]);
  String::from_utf8(super::bounded_command::capture_with_stdin(cmd,Stdio::from(self.stdin()?),limit,4096)?).ok()
 }
 pub(super) fn spawn_apply(&self,version:&str)->Option<std::process::Child>{
  if !self.still_current()||self::version(version).is_none(){return None}
  // Installer's signed updater is explicitly stdin-compatible; keep the two
  // second response grace while the immutable unlinked descriptor stays open.
  Command::new("/bin/sh").arg("-c").arg("sleep 2; exec /bin/sh -s -- --apply \"$1\" > /dev/null 2>&1").arg("monitor-update").arg(version)
   .stdin(Stdio::from(self.stdin()?)).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()
 }
 pub(super) fn spawn_rollback(&self,current:&str,previous:&str)->Option<std::process::Child>{
  if !self.still_current()||!self::version(previous).zip(self::version(current)).is_some_and(|(a,b)|a<b){return None}
  // The trusted manual no-argument rollback is never used by the web API.
  Command::new("/bin/sh").arg("-c").arg("sleep 2; exec /bin/sh -s -- --rollback \"$1\" \"$2\" > /dev/null 2>&1").arg("monitor-rollback").arg(current).arg(previous)
   .stdin(Stdio::from(self.stdin()?)).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()
 }

}
pub(super) fn snapshot()->Option<Snapshot>{
 let context=ready()?;let script_stamp=Stamp::at(&context.script)?;let marker_stamp=Stamp::at(&context.marker)?;
 let mut file=fs::File::open(&context.script).ok()?;if Stamp::from(&file.metadata().ok()?)!=script_stamp{return None}
 let mut bytes=Vec::new();(&mut file).take(128*1024+1).read_to_end(&mut bytes).ok()?;
 if bytes.len()>128*1024||Stamp::from(&file.metadata().ok()?)!=script_stamp{return None}
 let snapshot=Snapshot{context,script_stamp,marker_stamp,bytes};snapshot.still_current().then_some(snapshot)
}
fn verified_pair(snapshot:&Snapshot,argument:&str)->Option<(String,String)>{
 if !snapshot.still_current()||snapshot.run("--protocol",Duration::from_millis(500))?.as_str()!=format!("{PROTOCOL}\n"){return None}
 let result=snapshot.run(argument,Duration::from_secs(8))?;let mut parts=result.split_whitespace();
 let latest=parts.next()?;let current=parts.next()?;version(latest)?;version(current)?;if parts.next().is_some(){return None}
 snapshot.still_current().then(||(latest.to_owned(),current.to_owned()))
}
pub(super) fn check(snapshot:&Snapshot)->Option<(String,String)>{verified_pair(snapshot,"--check")}
pub(super) fn rollback_check(snapshot:&Snapshot)->Option<(String,String)>{
 let (previous,current)=verified_pair(snapshot,"--rollback-check")?;
 (version(&previous)?<version(&current)?).then_some((previous,current))
}
pub(super) fn matches_rollback(previous:&str,current:&str,running:&str,expected_current:&str,expected_previous:&str)->bool{
 current==expected_current&&current==running&&previous==expected_previous&&version(previous).zip(version(current)).is_some_and(|(a,b)|a<b)
}
pub(super) fn matches_target(latest:&str,current:&str,running:&str,expected:&str)->bool{
 latest==expected&&current==running&&version(latest).zip(version(current)).is_some_and(|(a,b)|a>b)
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn immutable_unlinked_script_descriptor_survives_path_replacement(){
  let root=std::env::temp_dir().join(format!("monitor-update-snapshot-{}",std::process::id()));fs::create_dir(&root).unwrap();
  let script=root.join("update.sh");let marker=root.join("update.protocol");
  let original=b"#!/bin/sh\nprintf 'signed-original:%s:%s\\n' \"$1\" \"$2\"\n";
  fs::write(&script,original).unwrap();fs::write(&marker,b"fixture-only").unwrap();
  let snapshot=Snapshot{context:Context{script:script.clone(),marker:marker.clone()},script_stamp:Stamp::at(&script).unwrap(),marker_stamp:Stamp::at(&marker).unwrap(),bytes:original.to_vec()};
  let fd=snapshot.stdin().unwrap();fs::write(&script,b"#!/bin/sh\nprintf 'legacy-unexpected'\n").unwrap();
  let mut cmd=Command::new("/bin/sh");cmd.args(["-s","--","--apply","1.3.1"]);
  let output=super::super::bounded_command::capture_with_stdin(cmd,Stdio::from(fd),Duration::from_millis(500),4096).unwrap();
  assert_eq!(output,b"signed-original:--apply:1.3.1\n");assert_eq!(fs::read_dir(&root).unwrap().count(),2);fs::remove_dir_all(&root).unwrap();
 }
 #[test]fn immutable_rollback_descriptor_keeps_exact_pair_after_path_replacement(){
  let root=std::env::temp_dir().join(format!("monitor-rollback-snapshot-{}",std::process::id()));fs::create_dir(&root).unwrap();
  let script=root.join("update.sh");let marker=root.join("update.protocol");
  let original=b"#!/bin/sh\nprintf 'signed-rollback:%s:%s:%s\\n' \"$1\" \"$2\" \"$3\"\n";
  fs::write(&script,original).unwrap();fs::write(&marker,b"fixture-only").unwrap();
  let snapshot=Snapshot{context:Context{script:script.clone(),marker:marker.clone()},script_stamp:Stamp::at(&script).unwrap(),marker_stamp:Stamp::at(&marker).unwrap(),bytes:original.to_vec()};
  let fd=snapshot.stdin().unwrap();fs::write(&script,b"#!/bin/sh\nprintf 'legacy-unexpected'\n").unwrap();
  let mut cmd=Command::new("/bin/sh");cmd.args(["-s","--","--rollback","1.3.2","1.3.1"]);
  let output=super::super::bounded_command::capture_with_stdin(cmd,Stdio::from(fd),Duration::from_millis(500),4096).unwrap();
  assert_eq!(output,b"signed-rollback:--rollback:1.3.2:1.3.1\n");assert_eq!(fs::read_dir(&root).unwrap().count(),2);fs::remove_dir_all(&root).unwrap();
 }
 #[test]fn rollback_exact_order_current_running_and_previous(){
  assert!(matches_rollback("1.3.0","1.3.1","1.3.1","1.3.1","1.3.0"));
  assert!(!matches_rollback("1.2.99","1.3.1","1.3.1","1.3.1","1.3.0"));
  assert!(!matches_rollback("1.3.0","1.3.2","1.3.2","1.3.1","1.3.0"));
  assert!(!matches_rollback("1.3.0","1.3.1","1.3.2","1.3.1","1.3.0"));
  assert!(!matches_rollback("1.3.2","1.3.1","1.3.1","1.3.1","1.3.2"));
  assert!(!matches_rollback("1.3.1","1.3.1","1.3.1","1.3.1","1.3.1"));
 }
 #[test]fn canonical_target_and_same_version_mismatch(){assert_eq!(version("1.3.0"),Some((1,3,0)));for s in ["1.03.0","+1.3.0","1.3","1.3.0?x","1.3.0&x=y","1.3.0\n","1.3.0.1"]{assert!(version(s).is_none());}assert!(matches_target("1.3.1","1.3.0","1.3.0","1.3.1"));assert!(!matches_target("1.3.2","1.3.0","1.3.0","1.3.1"));assert!(!matches_target("1.3.1","1.2.30","1.3.0","1.3.1"));assert!(!matches_target("1.3.0","1.3.0","1.3.0","1.3.0"));}
}
