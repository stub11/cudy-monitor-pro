//! Read-only identity evidence, independent of installer and action routing.
use serde_json::{json,Value};
use std::{fs,io::Read,os::unix::fs::PermissionsExt,path::{Path,PathBuf},process::{Command,Stdio},sync::{Mutex,OnceLock},thread,time::{Duration,Instant,SystemTime,UNIX_EPOCH}};

#[derive(Clone,Debug,PartialEq,Eq)]
struct Field { value:Option<String>, source:Option<&'static str>, availability:&'static str, reason:Option<&'static str> }
impl Field {
    fn known(value:impl Into<String>,source:&'static str)->Self{Self{value:Some(value.into()),source:Some(source),availability:"available",reason:None}}
    fn absent(source:Option<&'static str>,reason:&'static str)->Self{Self{value:None,source,availability:"unknown",reason:Some(reason)}}
    fn problem(source:&'static str,availability:&'static str,reason:&'static str)->Self{Self{value:None,source:Some(source),availability,reason:Some(reason)}}
    fn json(&self)->Value{json!({"value":self.value,"source":self.source,"availability":self.availability,"reason":self.reason})}
    fn as_str(&self)->Option<&str>{self.value.as_deref()}
}
#[derive(Clone)]
pub(super) struct Identity {
    platform:Field, firmware:Field, firmware_version:Field, manufacturer:Field, model:Field,
    architecture:Field, userland_abi:Field, monitor_abi:Field, package_arch:Field, firmware_target:Field,
    installation:Field, package_owner:Field, sampled_at:Option<u64>, created:Instant,
}
impl Identity {
    pub(super) fn model(&self)->&str{self.model.as_str().unwrap_or("Unknown device")}
    pub(super) fn platform(&self)->&str{self.platform.as_str().unwrap_or("Unknown platform")}
    pub(super) fn json(&self)->Value{json!({
        "schema_version":1,"sampled_at":self.sampled_at,"sample_age_sec":self.created.elapsed().as_secs(),
        "platform":self.platform.json(),"firmware":self.firmware.json(),"firmware_version":self.firmware_version.json(),
        "manufacturer":self.manufacturer.json(),"model":self.model.json(),"architecture":self.architecture.json(),
        "userland_abi":self.userland_abi.json(),"monitor_abi":self.monitor_abi.json(),"package_arch":self.package_arch.json(),
        "firmware_target":self.firmware_target.json(),"installation":self.installation.json(),"package_owner":self.package_owner.json()
    })}
}
fn at(root:&Path,path:&str)->PathBuf{root.join(path.trim_start_matches('/'))}
fn text(root:&Path,path:&str,max:usize)->Result<Option<String>,()> {
    let p=at(root,path);
    match fs::metadata(&p){Ok(m) if m.is_file()=>{},Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(None),_=>return Err(())}
    let file=fs::File::open(p).map_err(|_|())?;let mut data=Vec::new();
    file.take(max as u64+1).read_to_end(&mut data).map_err(|_|())?;
    if data.len()>max{return Err(())} String::from_utf8(data).map(Some).map_err(|_|())
}
// Simple unique assignments only; metadata is never sourced or executed.
fn assignment(data:&str,key:&str)->Result<Option<String>,()> {
    let mut result=None;
    for line in data.lines(){
        let Some((k,v))=line.split_once('=')else{continue};if k.trim()!=key{continue}
        if result.is_some(){return Err(())}
        let v=v.trim();let mut clean=v;
        if v.starts_with('\'')||v.starts_with('"'){
            if v.len()<2||v.as_bytes()[0]!=v.as_bytes()[v.len()-1]{return Err(())} clean=&v[1..v.len()-1];
        }
        if clean.is_empty()||clean.len()>120||!clean.bytes().all(|c|c.is_ascii_alphanumeric()||matches!(c,b'.'|b'_'|b'+'|b'/'|b'-'|b' ')){return Err(())}
        result=Some(clean.to_owned());
    }
    Ok(result)
}
fn assignment_field(data:&str,key:&str,source:&'static str)->Field{
    match assignment(data,key){Ok(Some(v))=>Field::known(v,source),Ok(None)=>Field::absent(Some(source),"not_reported"),Err(())=>Field::problem(source,"invalid","malformed_or_duplicate_field")}
}
fn identity_label(root:&Path,path:&'static str)->Field{
    match text(root,path,512){Ok(Some(raw))=>{
        let v=raw.trim_matches(|c:char|c=='\0'||c.is_whitespace());
        if v.is_empty()||v.chars().count()>120||v.chars().any(|c|c.is_control())||matches!(v.to_ascii_lowercase().as_str(),"unknown"|"default string"|"to be filled by o.e.m."|"arm64 router"|"not specified"){
            Field::problem(path,"invalid","empty_or_placeholder")
        }else{Field::known(v,path)}
    },Ok(None)=>Field::absent(Some(path),"not_reported"),Err(())=>Field::problem(path,"invalid","unreadable_or_malformed")}
}
fn elf_abi(root:&Path,path:&'static str)->Field{
    let p=at(root,path);if !fs::metadata(&p).is_ok_and(|m|m.is_file()){return Field::absent(Some(path),"not_reported")}
    let mut b=[0u8;20];if fs::File::open(p).and_then(|mut f|f.read_exact(&mut b)).is_err()||&b[..4]!=b"\x7fELF"||b[6]!=1{return Field::problem(path,"invalid","invalid_elf_header")}
    let machine=match b[5]{1=>u16::from_le_bytes([b[18],b[19]]),2=>u16::from_be_bytes([b[18],b[19]]),_=>0};
    let abi=match (b[4],b[5],machine){(2,1,183)=>"arm64-le",(1,1,8)=>"mipsel-32",(1,2,8)=>"mips-32-be",(1,1,40)=>"arm-32-le",(1,2,40)=>"arm-32-be",(2,1,62)=>"x86_64-le",(1,1,3)=>"x86-32-le",(2,1,243)=>"riscv64-le",_=>return Field::problem(path,"invalid","unsupported_elf_machine")};
    Field::known(abi,path)
}
fn arch_for(abi:&Field)->Field{
    let name=match abi.as_str(){Some("arm64-le")=>"ARM64",Some("mipsel-32")=>"MIPSEL",Some("mips-32-be")=>"MIPS",Some("arm-32-le"|"arm-32-be")=>"ARM",Some("x86_64-le")=>"x86_64",Some("x86-32-le")=>"x86",Some("riscv64-le")=>"RISCV64",_=>return abi.clone()};
    Field::known(name,abi.source.unwrap_or("userland ELF"))
}
fn native_tool(root:&Path,name:&str)->Option<PathBuf>{
    let opt=at(root,"/opt");let resolved_opt=fs::canonicalize(&opt).unwrap_or(opt.clone());
    for dir in ["/sbin","/usr/sbin","/bin","/usr/bin"]{
        let path=at(root,&format!("{dir}/{name}"));let Ok(meta)=fs::metadata(&path)else{continue};
        if !meta.is_file()||meta.permissions().mode()&0o111==0{continue}
        let Ok(real)=fs::canonicalize(&path)else{continue};
        if real.starts_with(&opt)||real.starts_with(&resolved_opt){continue}
        return Some(path);
    } None
}
fn native_registration(root:&Path)->Field{
    let Some(apk)=native_tool(root,"apk")else{return Field::absent(Some("native apk"),"package_manager_unavailable")};
    // Only read-only fixed metadata query; bounded and no output/logging.
    let Ok(mut child)=Command::new(apk).args(["info","-e","cudy-monitor-pro"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()else{return Field::absent(Some("apk info -e"),"query_failed")};
    let deadline=Instant::now()+Duration::from_millis(300);
    loop {match child.try_wait(){
        Ok(Some(status))=>return match status.code(){Some(0)=>Field::known("native_apk","apk info -e"),Some(1)=>Field::known("unregistered","apk info -e"),_=>Field::absent(Some("apk info -e"),"query_failed")},
        Ok(None) if Instant::now()<deadline=>thread::sleep(Duration::from_millis(15)),
        _=>{let _=child.kill();let _=child.wait();return Field::absent(Some("apk info -e"),"query_timeout")}
    }}
}
fn entware_registration(root:&Path)->(Field,Field){
    const STATUS:&str="/opt/lib/opkg/status";const LIST:&str="/opt/lib/opkg/info/cudy-monitor-pro.list";
    let Ok(Some(db))=text(root,STATUS,1024*1024)else{return (Field::absent(Some(STATUS),"package_database_unavailable"),Field::absent(Some(STATUS),"not_reported"))};
    let rows:Vec<_>=db.split("\n\n").filter(|row|row.lines().any(|line|line=="Package: cudy-monitor-pro")).collect();
    if rows.is_empty(){return (if db.lines().any(|line|line.starts_with("Package: ")){Field::known("unregistered",STATUS)}else{Field::absent(Some(STATUS),"package_database_unrecognized")},Field::absent(Some(STATUS),"not_reported"))}
    if rows.len()!=1{return (Field::problem(STATUS,"conflict","duplicate_package_records"),Field::absent(Some(STATUS),"not_reported"))}
    let mut states=rows[0].lines().filter_map(|line|line.strip_prefix("Status: "));
    if !states.next().is_some_and(|state|state.split_whitespace().last()==Some("installed"))||states.next().is_some(){return (Field::problem(STATUS,"invalid","unconfirmed_package_state"),Field::absent(Some(STATUS),"not_reported"))}
    let arch=rows[0].lines().filter_map(|line|line.strip_prefix("Architecture: ")).collect::<Vec<_>>();
    let package_arch=if arch.len()==1&&!arch[0].is_empty()&&arch[0].len()<80&&arch[0].bytes().all(|c|c.is_ascii_alphanumeric()||matches!(c,b'-'|b'_'|b'.')){Field::known(arch[0],STATUS)}else{Field::absent(Some(STATUS),"not_reported")};
    let owner=if text(root,LIST,16*1024).ok().flatten().is_some_and(|list|list.lines().any(|line|line=="/opt/bin/cudy-monitor-pro")){
        Field::known("entware_ipk","opkg status + package file list")
    }else{Field::absent(Some(LIST),"package_file_ownership_unconfirmed")};
    (owner,package_arch)
}
fn same_executable(root:&Path,running:&Path,expected:&str)->bool{
    fs::canonicalize(at(root,expected)).is_ok_and(|path|path==running)
}
fn probe(root:&Path,running:Option<PathBuf>,native_launch:bool,query_native:bool)->Identity{
    const OW:&str="/etc/openwrt_release";const OS:&str="/etc/os-release";
    let unknown=||Field::absent(None,"not_reported");
    let ow=text(root,OW,8192);let os=text(root,OS,8192);
    let mut platform=unknown();let mut firmware=unknown();let mut version=unknown();let mut target=unknown();let mut package_arch=unknown();
    let os_data=os.as_ref().ok().and_then(|x|x.as_deref()).unwrap_or("");
    let os_id=assignment(os_data,"ID");let os_name=assignment(os_data,"NAME");
    let id=os_id.as_ref().ok().and_then(|x|x.as_deref()).unwrap_or("").to_ascii_lowercase();
    let name=os_name.as_ref().ok().and_then(|x|x.as_deref()).unwrap_or("");
    let keenetic=matches!(id.as_str(),"keenetic"|"keeneticos"|"keenetic-ported")||(id.is_empty()&&matches!(name,"KeeneticOS"|"Keenetic"|"Keenetic Ported"));
    match ow{
        Ok(Some(data))=>{
            if assignment(&data,"DISTRIB_ID").ok().flatten().as_deref()!=Some("OpenWrt") {platform=Field::problem(OW,"invalid","invalid_openwrt_metadata");}
            else if os_id.is_err()||os_name.is_err()||(!id.is_empty()&&id!="openwrt")||keenetic||name.starts_with("Keenetic") {platform=Field::problem(OW,"conflict","conflicting_firmware_markers");}
            else {platform=Field::known("OpenWrt",OW);firmware=Field::known("OpenWrt",OW);version=assignment_field(&data,"DISTRIB_RELEASE",OW);target=assignment_field(&data,"DISTRIB_TARGET",OW);package_arch=assignment_field(&data,"DISTRIB_ARCH",OW);}
        },
        Err(())=>platform=Field::problem(OW,"invalid","unreadable_or_malformed_metadata"),
        Ok(None)=>{
            if os.is_err()||os_id.is_err()||os_name.is_err(){platform=Field::problem(OS,"invalid","invalid_os_metadata");}
            else if id=="openwrt"&&name.starts_with("Keenetic"){platform=Field::problem(OS,"conflict","conflicting_firmware_markers");}
            else if id=="openwrt"{platform=Field::known("OpenWrt",OS);firmware=Field::known("OpenWrt",OS);version=assignment_field(os_data,"VERSION_ID",OS);}
            else if keenetic {platform=Field::known("KeeneticOS",OS);firmware=if name.is_empty(){Field::known("KeeneticOS",OS)}else{Field::known(name,OS)};version=assignment_field(os_data,"VERSION_ID",OS);}
            else if !id.is_empty(){platform=Field::known("Linux",OS);firmware=if name.is_empty(){Field::known(id.clone(),OS)}else{Field::known(name,OS)};version=assignment_field(os_data,"VERSION_ID",OS);}
            else if native_tool(root,"ndmc").is_some(){platform=Field::known("NDM/Keenetic-compatible","native ndmc marker");firmware=Field::absent(Some("native ndmc marker"),"exact_firmware_unconfirmed");}
        }
    }
    // OpenWrt sysinfo is meaningful only on a verified OpenWrt identity.
    let mut model=unknown();if platform.as_str()==Some("OpenWrt"){model=identity_label(root,"/tmp/sysinfo/model")}
    if model.value.is_none(){for path in ["/proc/device-tree/model","/sys/firmware/devicetree/base/model","/sys/class/dmi/id/product_name"]{let candidate=identity_label(root,path);if candidate.value.is_some(){model=candidate;break} if candidate.availability=="invalid"{model=candidate}}}
    let mut manufacturer=identity_label(root,"/sys/class/dmi/id/sys_vendor");
    if manufacturer.value.is_none(){if let Some(value)=model.as_str(){for vendor in ["Cudy","Netis","Keenetic"]{if value.to_ascii_lowercase().starts_with(&format!("{} ",vendor.to_ascii_lowercase())){manufacturer=Field::known(vendor,model.source.unwrap_or("model vendor prefix"));break}}}}
    let mut userland_abi=elf_abi(root,"/bin/busybox");if userland_abi.value.is_none(){let shell=elf_abi(root,"/bin/sh");if shell.value.is_some()||userland_abi.availability=="unknown"{userland_abi=shell}}
    let architecture=arch_for(&userland_abi);
    let monitor_abi=Field::known(format!("{}-{}-{}",std::env::consts::ARCH,usize::BITS,if cfg!(target_endian="little"){"le"}else{"be"}),"running monitor build target");
    let mut installation=Field::absent(Some("/proc/self/exe"),"unrecognized_running_path");let mut package_owner=unknown();
    if let Some(exe)=running.as_ref(){
        if exe.to_string_lossy().ends_with(" (deleted)"){installation=Field::problem("/proc/self/exe","stale","running_executable_replaced");}
        else if same_executable(root,exe,"/usr/bin/cudy-monitor-pro"){
            if native_launch&&platform.as_str()==Some("OpenWrt"){
                package_owner=if query_native{native_registration(root)}else{Field::absent(Some("apk info -e"),"registration_not_sampled")};
                installation=match package_owner.as_str(){Some("native_apk")=>Field::known("native_apk","running path + launcher + apk registration"),Some("unregistered")=>Field::known("native_unregistered","running path + apk registration check"),_=>Field::known("native_apk_runtime","running path + native launcher; ownership unverified")};
            }else{installation=Field::problem("/proc/self/exe","conflict","native_path_or_launcher_mismatch");}
        }else if same_executable(root,exe,"/opt/bin/cudy-monitor-pro"){
            if native_launch{installation=Field::problem("/proc/self/exe","conflict","entware_path_with_native_launcher");}
            else{let (owner,arch)=entware_registration(root);package_owner=owner;if arch.value.is_some(){package_arch=arch;}
                installation=match package_owner.as_str(){Some("entware_ipk")=>Field::known("entware_ipk","running path + opkg registration + file list"),Some("unregistered") if text(root,"/opt/share/cudy-monitor/VERSION",128).ok().flatten().is_some_and(|v|v.trim()==env!("CARGO_PKG_VERSION"))=>Field::known("entware_standalone","running path + no opkg registration + monitor version marker"),_=>Field::known("entware_runtime","running path; package ownership unverified")};
            }
        }else if native_launch{installation=Field::problem("/proc/self/exe","conflict","native_launcher_with_unrecognized_path");}
    }
    // Two explicit ABI families that disagree must not be presented as a
    // compatible installation; other unknown package labels remain metadata.
    if let (Some(abi),Some(pkg))=(userland_abi.as_str(),package_arch.as_str()){
        let mismatch=(abi=="mipsel-32"&&pkg.starts_with("aarch64"))||(abi=="arm64-le"&&pkg.starts_with("mipsel"));
        if mismatch{package_arch=Field::problem(package_arch.source.unwrap_or("package metadata"),"conflict","package_arch_mismatch_userland");}
    }
    Identity{platform,firmware,firmware_version:version,manufacturer,model,architecture,userland_abi,monitor_abi,package_arch,firmware_target:target,installation,package_owner,sampled_at:SystemTime::now().duration_since(UNIX_EPOCH).ok().map(|d|d.as_secs()),created:Instant::now()}
}
static CACHE:OnceLock<Mutex<Option<Identity>>>=OnceLock::new();
pub(super) fn snapshot(fixture_root:&str,native_launch:bool)->Identity{
    let running=fs::read_link("/proc/self/exe").ok();
    // Debug fixtures never invoke host package commands, and are refreshed each
    // poll to permit missing/malformed regression cases. Production identity is
    // slow-changing and bounded to one probe per 30 s, outside telemetry locks.
    if !fixture_root.is_empty(){return probe(Path::new(fixture_root),running,native_launch,false)}
    let mut cache=CACHE.get_or_init(||Mutex::new(None)).lock().unwrap_or_else(|e|e.into_inner());
    let deleted=running.as_ref().is_some_and(|p|p.to_string_lossy().ends_with(" (deleted)"));
    if !deleted{if let Some(current)=cache.as_ref(){if current.created.elapsed()<Duration::from_secs(30)&&current.installation.availability!="stale"{return current.clone()}}}
    let identity=probe(Path::new("/"),running,native_launch,true);*cache=Some(identity.clone());identity
}

#[cfg(test)]
mod tests {
    use super::*;
    fn put(root:&Path,path:&str,value:&[u8]){let p=at(root,path);fs::create_dir_all(p.parent().unwrap()).unwrap();fs::write(p,value).unwrap();}
    fn elf(class:u8,endian:u8,machine:u16)->[u8;20]{let mut b=[0u8;20];b[..4].copy_from_slice(b"\x7fELF");b[4]=class;b[5]=endian;b[6]=1;b[18..20].copy_from_slice(&if endian==1{machine.to_le_bytes()}else{machine.to_be_bytes()});b}
    #[test] fn identity_cudy_netis_unknown_and_conflicting_fixtures(){
        let root=std::env::temp_dir().join(format!("monitor-identity-{}",std::process::id()));fs::create_dir(&root).unwrap();
        put(&root,"/etc/os-release",b"ID=keeneticos\nNAME='KeeneticOS'\nVERSION_ID=5.1.8\n");
        put(&root,"/proc/device-tree/model",b"Cudy WBR3000UAX\0");put(&root,"/bin/busybox",&elf(2,1,183));
        put(&root,"/opt/bin/cudy-monitor-pro",b"fixture");put(&root,"/opt/lib/opkg/status",b"Package: unrelated\nStatus: install ok installed\n");put(&root,"/opt/share/cudy-monitor/VERSION",env!("CARGO_PKG_VERSION").as_bytes());
        let run=fs::canonicalize(at(&root,"/opt/bin/cudy-monitor-pro")).unwrap();let cudy=probe(&root,Some(run.clone()),false,false);
        assert_eq!(cudy.platform(),"KeeneticOS");assert_eq!(cudy.model(),"Cudy WBR3000UAX");assert_eq!(cudy.manufacturer.as_str(),Some("Cudy"));assert_eq!(cudy.firmware_version.as_str(),Some("5.1.8"));assert_eq!(cudy.userland_abi.as_str(),Some("arm64-le"));assert_eq!(cudy.installation.as_str(),Some("entware_standalone"));
        put(&root,"/opt/lib/opkg/status",b"Package: cudy-monitor-pro\nStatus: install ok installed\nArchitecture: aarch64-3.10\n");put(&root,"/opt/lib/opkg/info/cudy-monitor-pro.list",b"/opt/bin/cudy-monitor-pro\n");let ipk=probe(&root,Some(run),false,false);assert_eq!(ipk.installation.as_str(),Some("entware_ipk"));assert_eq!(ipk.package_arch.as_str(),Some("aarch64-3.10"));
        put(&root,"/etc/openwrt_release",b"DISTRIB_ID='OpenWrt'\nDISTRIB_RELEASE='25.12.6'\nDISTRIB_TARGET='ramips/mt7621'\nDISTRIB_ARCH='mipsel_24kc'\n");let conflict=probe(&root,None,false,false);assert_eq!(conflict.platform.availability,"conflict");assert_eq!(conflict.platform(),"Unknown platform");
        put(&root,"/etc/os-release",b"ID=openwrt\nNAME=OpenWrt\n");put(&root,"/tmp/sysinfo/model",b"Netis N6\n");put(&root,"/bin/busybox",&elf(1,1,8));put(&root,"/usr/bin/cudy-monitor-pro",b"fixture");let netis=probe(&root,Some(fs::canonicalize(at(&root,"/usr/bin/cudy-monitor-pro")).unwrap()),true,false);
        assert_eq!(netis.platform(),"OpenWrt");assert_eq!(netis.model(),"Netis N6");assert_eq!(netis.architecture.as_str(),Some("MIPSEL"));assert_eq!(netis.package_arch.as_str(),Some("mipsel_24kc"));assert_eq!(netis.firmware_target.as_str(),Some("ramips/mt7621"));assert_eq!(netis.installation.as_str(),Some("native_apk_runtime"));assert!(netis.package_owner.value.is_none());
        put(&root,"/etc/openwrt_release",b"DISTRIB_ID='OpenWrt'\nDISTRIB_ARCH='aarch64_cortex-a53'\n");let mismatch=probe(&root,None,false,false);assert_eq!(mismatch.package_arch.availability,"conflict");
        let stale=probe(&root,Some(PathBuf::from("/usr/bin/cudy-monitor-pro (deleted)")),true,false);assert_eq!(stale.installation.availability,"stale");assert!(stale.installation.value.is_none());
        fs::remove_dir_all(&root).unwrap();fs::create_dir(&root).unwrap();let unknown=probe(&root,None,false,false);assert_eq!(unknown.model(),"Unknown device");assert_eq!(unknown.platform(),"Unknown platform");assert!(unknown.architecture.value.is_none());assert!(unknown.installation.value.is_none());
        put(&root,"/etc/openwrt_release",b"DISTRIB_ID='OpenWrt'\nDISTRIB_ID='OpenWrt'\n");let malformed=probe(&root,None,false,false);assert_eq!(malformed.platform.availability,"invalid");
        assert!(assignment("ID=$(touch /tmp/nope)","ID").is_err());fs::remove_dir_all(&root).unwrap();
    }
}
