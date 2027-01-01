#!/usr/bin/env python3
"""Prepare or verify a fresh signed bundle offline; never sign, install or publish."""
import argparse, hashlib, os, pathlib, re, stat, subprocess, sys, tempfile, tomllib
FILES=('cudy-monitor-pro-aarch64','cudy-monitor-pro-mipsel','S99cudy-monitor','update.sh','detect-lan.sh')
def require(ok,msg):
    if not ok: raise ValueError(msg)
def read(p,limit=16777216):
    # Capture one bounded regular-file snapshot; a symlink/FIFO/path swap is
    # never accepted, and the same captured bytes are used for every check.
    initial=p.lstat()
    reparse=getattr(stat,'FILE_ATTRIBUTE_REPARSE_POINT',0)
    require(stat.S_ISREG(initial.st_mode) and not (getattr(initial,'st_file_attributes',0)&reparse) and 0<initial.st_size<=limit,'unsafe asset')
    identity=lambda st:(st.st_dev,st.st_ino,st.st_size,st.st_mtime_ns,st.st_ctime_ns)
    flags=os.O_RDONLY|getattr(os,'O_NOFOLLOW',0)|getattr(os,'O_NONBLOCK',0)|getattr(os,'O_BINARY',0)
    fd=os.open(p,flags)
    with os.fdopen(fd,'rb') as f:
        st=os.fstat(f.fileno()); require(stat.S_ISREG(st.st_mode) and identity(st)==identity(initial),'asset changed')
        b=f.read(limit+1); after=os.fstat(f.fileno())
    require(len(b)==st.st_size and identity(after)==identity(st),'asset changed')
    return b
def sha(b):return hashlib.sha256(b).hexdigest()
def git(repo,c,path):
    require(re.fullmatch('[a-f0-9]{40}',c),'full reviewed source commit required')
    b=subprocess.check_output(['git','-C',str(repo),'show',f'{c}:{path}'],env={**os.environ,'GIT_NO_REPLACE_OBJECTS':'1'},timeout=20); require(0<len(b)<=16777216,'invalid source asset'); return b
def mips_static(b):
    if len(b)<108 or b[:7]!=b"\x7fELF\x01\x01\x01" or b[16:20]!=b"\x02\x00\x08\x00" or b[36:44]!=b"\x05\x10\x00\x70\x34\x00\x20\x00":return False
    num=lambda off,n=4:int.from_bytes(b[off:off+n],"little")
    ph,count=num(28),num(44,2)
    if ph<52 or not 1<=count<=32 or ph+count*32>len(b):return False
    abi=[]
    for i in range(count):
        p=ph+i*32;t=num(p)
        if t==3:return False # PT_INTERP
        if t==0x70000003:
            off,size=num(p+4),num(p+16)
            if off<52 or size!=24 or off+24>len(b):return False
            abi.append(b[off:off+24])
    return abi==[bytes((0,0,32,2,1,0,0,3,0,0,0,0,0,0,0,0,1,0,0,0,0,0,0,0))]
def canonical(a, binaries, key):
    assets=dict(binaries)
    for name,pin,cls,machine in [(FILES[0],a.arm64_sha256,2,183),(FILES[1],a.mipsel_sha256,1,8)]:
        b=assets[name]; require(re.fullmatch('[a-f0-9]{64}',pin) and sha(b)==pin,'independently reviewed binary digest mismatch'); require(len(b)>=20 and b[:4]==b'\x7fELF' and b[4:7]==bytes((cls,1,1)) and int.from_bytes(b[18:20],'little')==machine,'ELF architecture mismatch')
        if name==FILES[1]:require(mips_static(b),'MIPSEL static MIPS32r2 o32 soft-float ABI mismatch')
    cargo=tomllib.loads(git(a.repo,a.commit,'cudy-monitor/Cargo.toml').decode()); require(cargo.get('package',{}).get('version')=='1.3.0','wrong source release')
    for n in ('S99cudy-monitor','detect-lan.sh'):
        assets[n]=git(a.repo,a.commit,'cudy-monitor/scripts/'+n);require(assets[n].startswith(b'#!/bin/sh\n'),'invalid script header')
    require(re.fullmatch('[a-f0-9]{64}',a.public_key_sha256) and sha(key)==a.public_key_sha256 and key.startswith(b'-----BEGIN PUBLIC KEY-----\n'),'independent public-key fingerprint mismatch')
    updater=git(a.repo,a.commit,'cudy-monitor/scripts/signed-standalone-ota.sh'); require(updater.count(b'TRUST_KEY_SHA=unprovisioned\n')==1 and b'"$STATE/fresh"' in updater,'updater genesis template invalid'); assets['update.sh']=updater.replace(b'TRUST_KEY_SHA=unprovisioned\n',f'TRUST_KEY_SHA={a.public_key_sha256}\n'.encode())
    template=git(a.repo,a.commit,'cudy-monitor/scripts/signed-fresh-standalone.sh'); require(template.count(b'TRUST_KEY_SHA=unprovisioned\n')==1 and b"SYSTEM_ROOT=''\n" in template,'invalid production launcher template')
    launcher=template.replace(b'TRUST_KEY_SHA=unprovisioned\n',f'TRUST_KEY_SHA={a.public_key_sha256}\n'.encode())
    manifest=('monitor-pro-standalone-fresh-v2\nversion=1.3.0\nchannel=stable\nlayout=standalone\n'+''.join(f'{sha(assets[n])}  {n}\n' for n in FILES)).encode('ascii')
    return assets,launcher,manifest
def prepare(a):
    key=read(a.public_key,16384)
    assets,launcher,manifest=canonical(a,{FILES[0]:read(a.arm64),FILES[1]:read(a.mipsel)},key)
    a.output.mkdir(mode=0o700,parents=False,exist_ok=False);bundle=a.output/'bundle';bundle.mkdir(mode=0o700)
    for n,b in (*assets.items(),('manifest.txt',manifest)):(bundle/n).write_bytes(b);(bundle/n).chmod(0o600)
    (a.output/'fresh-release.pem').write_bytes(key);(a.output/'fresh-release.pem').chmod(0o600)
    (a.output/'fresh-install.sh').write_bytes(launcher);(a.output/'fresh-install.sh').chmod(0o700)
    print('Unsigned exact manifest prepared; independent offline maintainer signature required before any install')
    print('manifest SHA256',sha(manifest));print('independent launcher SHA256',sha(launcher));print('public key SHA256',sha(key))
def exact_entries(path, names):
    require(stat.S_ISDIR(path.lstat().st_mode) and not (getattr(path.lstat(),'st_file_attributes',0)&getattr(stat,'FILE_ATTRIBUTE_REPARSE_POINT',0)), 'unsafe bundle directory')
    require({p.name for p in path.iterdir()}==set(names), 'unexpected or missing bundle entries')
def check_rsa_signature(key, manifest, signature):
    # No payload is executed, no candidate public key is trusted. Only use
    # locally captured byte copies in a private temporary directory.
    with tempfile.TemporaryDirectory(prefix='monitor-fresh-signature-') as name:
        root=pathlib.Path(name)
        for n,b in (('key.pem',key),('manifest.txt',manifest),('manifest.sig',signature)):
            (root/n).write_bytes(b); (root/n).chmod(0o600)
        rsa=subprocess.run(['openssl','rsa','-pubin','-in',str(root/'key.pem'),'-noout','-modulus'],capture_output=True,timeout=10)
        modulus=rsa.stdout.strip()
        require(rsa.returncode==0 and re.fullmatch(rb'Modulus=[0-9A-Fa-f]+',modulus) and int(modulus[8:],16).bit_length()>=2048,'unsupported RSA signer')
        sig=subprocess.run(['openssl','dgst','-sha256','-verify',str(root/'key.pem'),'-signature',str(root/'manifest.sig'),str(root/'manifest.txt')],capture_output=True,timeout=10)
        require(sig.returncode==0,'signature verification failed')
def verify(a):
    # Source commit, tree, independent build digests and signer pin MUST be
    # supplied via the trusted build ledger, never from downloaded artifacts.
    require(re.fullmatch('[a-f0-9]{40}',a.commit) and re.fullmatch('[a-f0-9]{40}',a.expected_tree),'full reviewed commit/tree required')
    tree=subprocess.check_output(['git','-C',str(a.repo),'rev-parse',a.commit+'^{tree}'],env={**os.environ,'GIT_NO_REPLACE_OBJECTS':'1'},text=True,timeout=10).strip()
    require(tree==a.expected_tree,'reviewed source tree mismatch')
    exact_entries(a.bundle_root,('bundle','fresh-install.sh','fresh-release.pem'))
    bundle=a.bundle_root/'bundle'
    exact_entries(bundle,(*FILES,'manifest.txt','manifest.sig'))
    key=read(a.public_key,16384)
    require(read(a.bundle_root/'fresh-release.pem',16384)==key,'bundled key differs from independently trusted key')
    observed={n:read(bundle/n) for n in FILES}
    assets,launcher,manifest=canonical(a,{n:observed[n] for n in FILES[:2]},key)
    require(observed==assets,'bundle scripts differ from exact reviewed source')
    require(re.fullmatch('[a-f0-9]{64}',a.launcher_sha256) and sha(launcher)==a.launcher_sha256,'independent launcher fingerprint mismatch')
    require(read(a.bundle_root/'fresh-install.sh')==launcher,'launcher differs from exact reviewed source')
    require(read(bundle/'manifest.txt',4096)==manifest,'manifest is not the exact canonical reviewed bytes')
    check_rsa_signature(key,manifest,read(bundle/'manifest.sig',16384))
    # This proves bytes and signature at time of verification, not real
    # hardware tests, authorization, package-manager provenance, or approval.
    print('OFFLINE FRESH ARTIFACT VERIFIED; install_authorized=false; release_authorized=false')
    print('reviewed commit',a.commit);print('reviewed tree',tree)
    print('manifest SHA256',sha(manifest));print('independent launcher SHA256',sha(launcher));print('public key SHA256',sha(key))
def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('action',nargs='?',choices=('prepare','verify'),default='prepare')
    for arg in ('repo','public-key'):p.add_argument('--'+arg,type=pathlib.Path,required=True)
    for arg in ('arm64','mipsel','output','bundle-root'):p.add_argument('--'+arg,type=pathlib.Path)
    for arg in ('commit','arm64-sha256','mipsel-sha256','public-key-sha256'):p.add_argument('--'+arg,required=True)
    for arg in ('expected-tree','launcher-sha256'):p.add_argument('--'+arg)
    a=p.parse_args()
    if a.action=='prepare':
        if not (a.arm64 and a.mipsel and a.output) or a.bundle_root or a.launcher_sha256 or a.expected_tree:p.error('prepare requires --arm64 --mipsel --output')
    else:
        if not (a.bundle_root and a.launcher_sha256 and a.expected_tree) or a.arm64 or a.mipsel or a.output:p.error('verify requires --bundle-root --expected-tree --launcher-sha256')
    try:{'prepare':prepare,'verify':verify}[a.action](a)
    except (OSError,ValueError,subprocess.SubprocessError) as e:print('Refused:',type(e).__name__ if not isinstance(e,ValueError) else e,file=sys.stderr);return 1
    return 0
if __name__=='__main__':raise SystemExit(main())
