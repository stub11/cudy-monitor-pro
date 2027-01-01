#!/usr/bin/env python3
"""Synthetic root, disposable signer, fixture-only processes; actual installer entrypoint."""
import hashlib, os, pathlib, re, shutil, subprocess, tempfile
ROOT=pathlib.Path(__file__).resolve().parents[1]
TEMPLATE=(ROOT/'cudy-monitor/scripts/signed-fresh-standalone.sh').read_text()
FILES=('cudy-monitor-pro-aarch64','cudy-monitor-pro-mipsel','S99cudy-monitor','update.sh','detect-lan.sh')
UPDATER=(ROOT/'cudy-monitor/scripts/signed-standalone-ota.sh').read_text()
# Fake executable shell fixtures cannot satisfy an ELF ABI parser. Exercise
# actual parser separately below on constructed headers, replace only private
# fixture copy with the architecture mock (never the tracked production code).
def fixture_elf(source):
    out,n=re.subn(r'^elf_mips_static\(\)\{\n.*?^}', 'elf_mips_static(){ [ "$(elf_arch "$1")" = mipsel ]; }',source,flags=re.M|re.S);assert n==1;return out

def mips_header():
    b=bytearray(108);b[:7]=b'\x7fELF\x01\x01\x01';b[16:20]=b'\x02\x00\x08\x00';b[28:32]=(52).to_bytes(4,'little');b[36:44]=b'\x05\x10\x00\x70\x34\x00\x20\x00';b[44:46]=(1).to_bytes(2,'little')
    b[52:56]=(0x70000003).to_bytes(4,'little');b[56:60]=(84).to_bytes(4,'little');b[68:72]=(24).to_bytes(4,'little');b[84:]=bytes((0,0,32,2,1,0,0,3,0,0,0,0,0,0,0,0,1,0,0,0,0,0,0,0));return bytes(b)

def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def write(p,s,mode=0o600):p.parent.mkdir(parents=True,exist_ok=True);p.write_text(s);p.chmod(mode)
def sh(p,s):write(p,'#!/bin/sh\n'+s,0o700)
with tempfile.TemporaryDirectory(prefix='monitor-fresh-fixture-') as name:
 base=pathlib.Path(name); key=base/'private.pem'; pub=base/'public.pem'
 subprocess.run(['openssl','genpkey','-algorithm','RSA','-pkeyopt','rsa_keygen_bits:2048','-out',str(key)],check=True,capture_output=True)
 subprocess.run(['openssl','pkey','-in',str(key),'-pubout','-out',str(pub)],check=True,capture_output=True)
 # Builder reads exact tracked source and checks two independent fixture ELF
 # digests; these tiny headers are never executable. Actual full reviewed
 # binary inputs were independently exercised in the local build ledger.
 commit=subprocess.check_output(['git','-C',str(ROOT),'rev-parse','HEAD'],text=True).strip()
 for n,cls,machine in [('arm',2,183),('mips',1,8)]:
  b=bytearray(20);b[:7]=b'\x7fELF'+bytes((cls,1,1));b[18:20]=machine.to_bytes(2,'little');(base/n).write_bytes(mips_header() if n=='mips' else b)
 args=['python3',str(ROOT/'scripts/prepare-signed-fresh-standalone.py'),'--repo',str(ROOT),'--commit',commit,'--arm64',str(base/'arm'),'--mipsel',str(base/'mips'),'--arm64-sha256',sha(base/'arm'),'--mipsel-sha256',sha(base/'mips'),'--public-key',str(pub),'--public-key-sha256',sha(pub)]
 builder=subprocess.run(args+['--output',str(base/'prepared')],capture_output=True,text=True);assert builder.returncode==0,builder.stderr
 assert not (base/'prepared/bundle/manifest.sig').exists();assert (base/'prepared/bundle/manifest.txt').read_text().splitlines()[0]=='monitor-pro-standalone-fresh-v2'
 # Real embedded shell ABI parser: exact header accepted, incompatible or
 # malformed ABI/program table denied. No fixture executable is run here.
 for source in (TEMPLATE,UPDATER):
  parser=base/'elf-parser.sh';f=re.search(r'^elf_mips_static\(\)\{\n.*?^}',source,re.M|re.S);assert f;write(parser,f.group()+'\n')
  for offset,value in [(None,None),(91,1),(39,1),(40,0),(44,33),(28,255),(55,0),(84,1)]:
   v=bytearray(mips_header())
   if offset is not None:v[offset]=value
   (base/'elf-case').write_bytes(v);p=subprocess.run(['/bin/sh','-c','. "$1"; elf_mips_static "$2"','fixture',str(parser),str(base/'elf-case')],capture_output=True);assert (p.returncode==0)==(offset is None),(offset,p.stderr)

 bad=subprocess.run(args+['--arm64-sha256','0'*64,'--output',str(base/'bad-prepared')],capture_output=True);assert bad.returncode!=0 and not (base/'bad-prepared').exists()
 def setup(case,arch='aarch64',fail_init=False):
  r=base/case; r.mkdir(mode=0o700)
  for n in ('opt/bin','opt/etc/init.d','opt/share','opt/lib/opkg/info','opt/var/run','bin','sbin','proc','bundle','mock','etc'): (r/n).mkdir(parents=True,exist_ok=True)
  sh(r/'bin/sh','exit 0\n'); sh(r/'sbin/ndmc','exit 0\n')
  write(r/'proc/mounts',f'/dev/fixture {r}/opt ext4 rw 0 0\n'); write(r/'proc/cpuinfo','isa : mips1 mips2 mips32r2\n')
  write(r/'opt/lib/opkg/status','Package: fixture\nVersion: 1.0\nArchitecture: all\nStatus: install ok installed\n\n'); write(r/'opt/lib/opkg/info/fixture.list','/opt/bin/fixture\n')
  sh(r/'opt/bin/opkg','case "$*" in "status cudy-monitor-pro") exit 0;; print-architecture) if [ "$FIX_ARCH" = aarch64 ]; then echo "arch aarch64-3.10 10"; else echo "arch mipsel-3.4 10"; fi;; *) exit 99;; esac\n')
  sh(r/'mock/id','if [ "$*" = -u ]; then echo 0; else exit 1;fi\n')
  sh(r/'mock/stat',"case \"$2\" in %u) echo 0;; %u:%a) printf '0:%s\\n' \"$(/usr/bin/stat -c %a \"$3\")\";; %a:%u:%g) printf '%s:0:0\\n' \"$(/usr/bin/stat -c %a \"$3\")\";; *) exec /usr/bin/stat \"$@\";; esac\n")
  sh(r/'mock/uname','case "$1" in -m) echo "$FIX_MACHINE";; -r) echo "$FIX_KERNEL";; *) exit 1;; esac\n')
  # ELF structure is fixture-only: no real machine code runs; production
  # builder is independently tested on exact actual ARM64/MIPSEL ELFs.
  sh(r/'mock/od','for a in "$@"; do last=$a; done; case "$last" in *-aarch64) cls=2;mach=183;; *-mipsel) cls=1;mach=8;; */bin/sh) if [ "$FIX_ARCH" = aarch64 ]; then cls=2;mach=183;else cls=1;mach=8;fi;; *) exit 1;; esac; echo "127 69 76 70 $cls 1 1 0 0 0 0 0 0 0 0 0 2 0 $mach 0"\n')
  sh(r/'mock/pidof','[ -f "$FIX_ROOT/running" ] || exit 1; cat "$FIX_ROOT/running"\n')
  sh(r/'mock/curl',"[ \"$FIX_HEALTH\" = yes ] || exit 1; for a in \"$@\"; do last=$a; done; case \"$last\" in */health) echo ok;; */api/auth/status) printf '%s\\n' '{\"enabled\":false,\"state\":\"disabled\",\"bootstrap\":\"local_admin\"}';; http://127.0.0.1:8237/api/service/action-status) echo 200;; http://*/api/service/action-status) echo 403;; *) echo unexpected >> \"$FIX_ROOT/external-trace\"; exit 91;; esac\n")
  sh(r/'mock/df',"printf 'Filesystem 1024-blocks Used Available Capacity Mounted on\\nfixture 100000 0 90000 0%% /\\n'\n")
  sh(r/'mock/sync','exit 0\n'); sh(r/'mock/sleep','exit 0\n')
  for n in FILES[:2]:sh(r/'bundle'/n,'case "$*" in --version) echo "cudy-monitor-pro 1.3.0";; "--home-lan-detect entware") [ "$FIX_HOME" = yes ] || exit 1; printf "%s.%s.%s.%s\\n" 10 77 9 1;; *) exit 1;; esac\n')
  sh(r/'bundle'/'detect-lan.sh','exit 0\n')
  write(r/'bundle'/'update.sh',fixture_elf(UPDATER).replace("SYSTEM_ROOT=''",f"SYSTEM_ROOT='{r}'",1).replace('TRUST_KEY_SHA=unprovisioned',f'TRUST_KEY_SHA={sha(pub)}',1),0o700)
  if fail_init: sh(r/'bundle'/'S99cudy-monitor','exit 1\n')
  else: sh(r/'bundle'/'S99cudy-monitor','case "$1" in start) printf "%s\\n" "$FIX_PID" > "$FIX_ROOT/opt/var/run/cudy-monitor-pro.pid"; printf "%s\\n" "$FIX_PID" > "$FIX_ROOT/running"; mkdir -p "$FIX_ROOT/proc/$FIX_PID"; ln -sf "$FIX_ROOT/opt/bin/cudy-monitor-pro" "$FIX_ROOT/proc/$FIX_PID/exe";; stop) rm -f "$FIX_ROOT/opt/var/run/cudy-monitor-pro.pid" "$FIX_ROOT/running" "$FIX_ROOT/proc/$FIX_PID/exe";; *) exit 1;; esac\n')
  mf='monitor-pro-standalone-fresh-v2\nversion=1.3.0\nchannel=stable\nlayout=standalone\n'+''.join(f'{sha(r/"bundle"/n)}  {n}\n' for n in FILES)
  write(r/'bundle'/'manifest.txt',mf)
  subprocess.run(['openssl','dgst','-sha256','-sign',str(key),'-out',str(r/'bundle'/'manifest.sig'),str(r/'bundle'/'manifest.txt')],check=True,capture_output=True);(r/'bundle'/'manifest.sig').chmod(0o600)
  shutil.copyfile(pub,r/'fresh-release.pem');(r/'fresh-release.pem').chmod(0o600)
  write(r/'fresh-install.sh',fixture_elf(TEMPLATE).replace("SYSTEM_ROOT=''",f"SYSTEM_ROOT='{r}'",1).replace('TRUST_KEY_SHA=unprovisioned',f'TRUST_KEY_SHA={sha(pub)}',1),0o700)
  return r
 def invoke(r,mode,arch='aarch64',home='yes',machine=None,kernel='4.9-fixture',health='yes',pid=999999):
  env={**os.environ,'PATH':str(r/'mock')+':/usr/bin:/bin','FIX_ROOT':str(r),'FIX_ARCH':arch,'FIX_MACHINE':machine or arch,'FIX_HOME':home,'FIX_HEALTH':health,'FIX_KERNEL':kernel,'FIX_PID':str(pid)}
  return subprocess.run(['/bin/sh',str(r/'fresh-install.sh'),mode],env=env,capture_output=True,text=True,timeout=25)
 def ota(r,arch,pid,*args):
  e={**os.environ,'PATH':str(r/'mock')+':/usr/bin:/bin','FIX_ROOT':str(r),'FIX_ARCH':arch,'FIX_MACHINE':arch,'FIX_HOME':'yes','FIX_HEALTH':'yes','FIX_KERNEL':'4.9-fixture','FIX_PID':str(pid)}
  return subprocess.run(['/bin/sh',str(r/'opt/share/cudy-monitor/update.sh'),*args],env=e,capture_output=True,text=True,timeout=45)
 def sign_next(r,arch,source='1.3.0',target='1.3.1',wrong=False,wrong_arch=False):
  state=r/'opt/share/cudy-monitor/signed-ota';box=state/'inbox';old=state/(state/'current').read_text().strip()/'next';box.mkdir(mode=0o700,exist_ok=True)
  names=['cudy-monitor-pro-'+arch,'S99cudy-monitor','update.sh','detect-lan.sh'];abi='aarch64-3.10' if (arch=='aarch64')!=wrong_arch else 'mipsel-3.4'
  sh(box/names[0],f'[ "$*" = --version ] && echo "cudy-monitor-pro {target}"\n')
  for n in names[1:]:shutil.copyfile(old/n,box/n);(box/n).chmod(0o700)
  prev=[sha(old/n) for n in names];prev[0]='0'*64 if wrong else prev[0]
  mf=f'monitor-pro-standalone-ota-v3\ncurrent={source}\nversion={target}\narch={abi}\nchannel=stable\nlayout=standalone\n'+''.join(f'{h}  previous:{n}\n' for h,n in zip(prev,names))+''.join(f'{sha(box/n)}  {n}\n' for n in names)
  write(box/'manifest.txt',mf);subprocess.run(['openssl','dgst','-sha256','-sign',str(key),'-out',str(box/'manifest.sig'),str(box/'manifest.txt')],check=True,capture_output=True);(box/'manifest.sig').chmod(0o600)
 def assert_absent(r):
  for n in ('bin/cudy-monitor-pro','etc/init.d/S99cudy-monitor','etc/cudy-monitor','share/cudy-monitor','var/run/cudy-monitor-pro.pid','share/.monitor-fresh-lock'):assert not (r/'opt'/n).exists(),(r,n)
 def denied(case,modify=lambda r:None,**kwargs):
  r=setup(case);modify(r);p=invoke(r,'--apply',**kwargs);assert p.returncode!=0,(case,p.stdout,p.stderr);assert not (r/'opt/bin/cudy-monitor-pro').exists(),case;return r
 r=setup('check');p=invoke(r,'--check');assert p.returncode==0,p.stderr;assert_absent(r)
 for arch,home in [('aarch64','yes'),('mipsel','no')]:
  r=setup('apply-'+arch,arch);child=subprocess.Popen(['sleep','60'])
  try:
   p=invoke(r,'--apply',arch=arch,home=home,pid=child.pid);assert p.returncode==0,(p.stdout,p.stderr)
   config=r/'opt/etc/cudy-monitor/bind';expected='.'.join(map(str,(10,77,9,1)))+':8237\n' if home=='yes' else '127.0.0.1:8237\n';assert config.read_text()==expected
   assert sha(r/'opt/bin/cudy-monitor-pro')==sha(r/'bundle'/('cudy-monitor-pro-'+arch));assert (r/'opt/share/cudy-monitor/update.protocol').read_text()=='monitor-signed-inbox-v1\n';assert (r/'opt/share/cudy-monitor/signed-ota/current').read_text()=='fresh\n';assert not (r/'opt/share/.monitor-fresh-lock').exists()
   old=sha(config);p=invoke(r,'--apply',arch=arch,pid=child.pid);assert p.returncode!=0 and sha(config)==old
   installed=r/'opt/bin/cudy-monitor-pro';before=sha(installed)
   p=ota(r,arch,child.pid,'--rollback-check');assert p.returncode!=0,(p.stdout,p.stderr)
   p=ota(r,arch,child.pid,'--check');assert p.returncode!=0 and not (r/'external-trace').exists(),(p.stdout,p.stderr)
   lock=r/'opt/share/.monitor-fresh-lock';lock.mkdir();p=ota(r,arch,child.pid,'--check');assert p.returncode!=0 and 'journal retained' in p.stderr;lock.rmdir()
   sign_next(r,arch);p=ota(r,arch,child.pid,'--check');assert p.returncode==0 and p.stdout.strip()=='1.3.1 1.3.0',(p.stdout,p.stderr)
   genesis=r/'opt/share/cudy-monitor/signed-ota/fresh/next';extra=genesis/'unknown';write(extra,'unknown');p=ota(r,arch,child.pid,'--check');assert p.returncode!=0 and sha(installed)==before;extra.unlink()
   manifest=genesis/'manifest.txt';original=manifest.read_bytes();manifest.write_bytes(original+b'X');p=ota(r,arch,child.pid,'--check');assert p.returncode!=0 and sha(installed)==before;manifest.write_bytes(original)
   sign_next(r,arch,wrong=True);p=ota(r,arch,child.pid,'--apply','1.3.1');assert p.returncode!=0 and sha(installed)==before,(p.stdout,p.stderr)
   sign_next(r,arch,wrong_arch=True);p=ota(r,arch,child.pid,'--apply','1.3.1');assert p.returncode!=0 and sha(installed)==before,(p.stdout,p.stderr)
   sign_next(r,arch);p=ota(r,arch,child.pid,'--check');assert p.returncode==0 and p.stdout.strip()=='1.3.1 1.3.0',(p.stdout,p.stderr)
   p=ota(r,arch,child.pid,'--apply','1.3.2');assert p.returncode!=0 and sha(installed)==before,(p.stdout,p.stderr)
   p=ota(r,arch,child.pid,'--apply','1.3.1');assert p.returncode==0,(p.stdout,p.stderr);assert sha(installed)!=before and sha(config)==old
   p=ota(r,arch,child.pid,'--rollback-check');assert p.returncode==0 and p.stdout.strip()=='1.3.0 1.3.1',(p.stdout,p.stderr)
   after=sha(installed);p=ota(r,arch,child.pid,'--rollback','1.3.1','1.2.30');assert p.returncode!=0 and sha(installed)==after,(p.stdout,p.stderr)
   sign_next(r,arch,source='1.3.1',target='1.3.2');p=ota(r,arch,child.pid,'--apply','1.3.2');assert p.returncode==0,(p.stdout,p.stderr)
   p=ota(r,arch,child.pid,'--rollback-check');assert p.returncode==0 and p.stdout.strip()=='1.3.1 1.3.2',(p.stdout,p.stderr)
   p=ota(r,arch,child.pid,'--rollback','1.3.2','1.3.1');assert p.returncode==0 and sha(installed)==after,(p.stdout,p.stderr)
   p=ota(r,arch,child.pid,'--rollback','1.3.1','1.3.0');assert p.returncode==0,(p.stdout,p.stderr);assert sha(installed)==before and sha(config)==old
   assert (r/'opt/share/cudy-monitor/signed-ota/current').read_text()=='fresh\n'

  finally:child.terminate();child.wait(timeout=5)
 for case,modify in [
  ('tamper',lambda r:(r/'bundle'/FILES[0]).write_text('tamper')),
  ('signature',lambda r:(r/'bundle/manifest.sig').write_text('invalid')),
  ('pin',lambda r:(r/'fresh-release.pem').write_text('other')),
  ('unknown-existing',lambda r:write(r/'opt/etc/cudy-monitor/bind','unknown')),
  ('package-owned',lambda r:write(r/'opt/lib/opkg/info/fixture.list','/opt/bin/cudy-monitor-pro\n')),
  ('package-db',lambda r:write(r/'opt/lib/opkg/status','Package: cudy-monitor-pro\nVersion: 1.0\nStatus: install ok installed\n')),
  ('native-openwrt',lambda r:write(r/'etc/openwrt_release',"DISTRIB_ID='OpenWrt'\n")),
  ('volatile-mount',lambda r:write(r/'proc/mounts',f'fixture {r}/opt tmpfs rw 0 0\n')),
  ('unsafe-mode',lambda r:(r/'opt/share').chmod(0o777)),
  ('unknown-lock',lambda r:(r/'opt/share/.monitor-fresh-lock').mkdir()),
 ]:denied(case,modify)
 denied('arch-mismatch',machine='mips');denied('old-kernel',kernel='3.10-fixture')
 r=setup('start-failure',fail_init=True);p=invoke(r,'--apply');assert p.returncode!=0,(p.stdout,p.stderr);assert_absent(r)
 def resign(r):
  mf='monitor-pro-standalone-fresh-v2\nversion=1.3.0\nchannel=stable\nlayout=standalone\n'+''.join(f'{sha(r/"bundle"/n)}  {n}\n' for n in FILES);write(r/'bundle'/'manifest.txt',mf)
  subprocess.run(['openssl','dgst','-sha256','-sign',str(key),'-out',str(r/'bundle'/'manifest.sig'),str(r/'bundle'/'manifest.txt')],check=True,capture_output=True)
 r=setup('stale-pid-failure');sh(r/'bundle'/'S99cudy-monitor','echo 999999 > "$FIX_ROOT/opt/var/run/cudy-monitor-pro.pid"; exit 1\n');resign(r);p=invoke(r,'--apply');assert p.returncode!=0;assert_absent(r)
 # Deliberately fake PID evidence that points to a different file. The child
 # is fixture-owned and must remain alive; unknown journal is retained.
 r=setup('unknown-process');sh(r/'bundle'/'S99cudy-monitor','printf "%s\\n" "$FIX_PID" > "$FIX_ROOT/opt/var/run/cudy-monitor-pro.pid"; printf "%s\\n" "$FIX_PID" > "$FIX_ROOT/running"; mkdir -p "$FIX_ROOT/proc/$FIX_PID"; ln -s "$FIX_ROOT/bin/sh" "$FIX_ROOT/proc/$FIX_PID/exe"; exit 1\n');resign(r)
 child=subprocess.Popen(['sleep','60'])
 try:
  p=invoke(r,'--apply',pid=child.pid);assert p.returncode!=0 and child.poll() is None and (r/'opt/share/.monitor-fresh-lock').exists(),(p.stdout,p.stderr)
 finally:child.terminate();child.wait(timeout=5)
 print('PASS actual fresh entrypoint ARM64/MIPSEL → two signed v3 generations → exact two rollbacks to fresh, preserved config, wrong architecture/source/target/rollback pair, tampered genesis/extra receipt/journal/remote denial, fresh failure cleanup and unknown PID retained; synthetic processes only')
