#!/usr/bin/env python3
"""Offline CLI regression using disposable keys and synthetic architecture headers."""
import hashlib
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT=Path(__file__).resolve().parents[1]
SCRIPT=ROOT/'scripts/prepare-signed-fresh-standalone.py'
FILES=('cudy-monitor-pro-aarch64','cudy-monitor-pro-mipsel','S99cudy-monitor','update.sh','detect-lan.sh')

def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def mips_header():
    b=bytearray(116);b[:7]=b'\x7fELF\x01\x01\x01';b[16:20]=b'\x02\x00\x08\x00';b[28:32]=(52).to_bytes(4,'little');b[36:44]=b'\x05\x10\x00\x70\x34\x00\x20\x00';b[44:46]=(1).to_bytes(2,'little')
    b[52:56]=(0x70000003).to_bytes(4,'little');b[56:60]=(84).to_bytes(4,'little');b[68:72]=(24).to_bytes(4,'little');b[84:108]=bytes((0,0,32,2,1,0,0,3,0,0,0,0,0,0,0,0,1,0,0,0,0,0,0,0));return bytes(b)
def make_signer(root,name,bits=2048):
    private=root/(name+'-private.pem');public=root/(name+'-public.pem')
    subprocess.run(['openssl','genpkey','-algorithm','RSA','-pkeyopt',f'rsa_keygen_bits:{bits}','-out',str(private)],check=True,capture_output=True,timeout=10)
    subprocess.run(['openssl','pkey','-in',str(private),'-pubout','-out',str(public)],check=True,capture_output=True,timeout=10)
    return private,public

def sign(root,key):
    subprocess.run(['openssl','dgst','-sha256','-sign',str(key),'-out',str(root/'bundle/manifest.sig'),str(root/'bundle/manifest.txt')],check=True,capture_output=True,timeout=10)
def rewrite_manifest(root):
    bundle=root/'bundle';(bundle/'manifest.txt').write_text('monitor-pro-standalone-fresh-v2\nversion=1.3.0\nchannel=stable\nlayout=standalone\n'+''.join(f'{sha(bundle/n)}  {n}\n' for n in FILES),encoding='ascii')

class FreshVerifier(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temp=tempfile.TemporaryDirectory(prefix='monitor-verifier-fixture-');cls.addClassCleanup(cls.temp.cleanup);cls.base=Path(cls.temp.name)
        cls.key,cls.public=make_signer(cls.base,'fixture')
        cls.other_key,cls.other_public=make_signer(cls.base,'other')
        cls.commit=subprocess.check_output(['git','-C',str(ROOT),'rev-parse','HEAD'],text=True).strip()
        cls.tree=subprocess.check_output(['git','-C',str(ROOT),'rev-parse','HEAD^{tree}'],text=True).strip()
        arm=cls.base/'arm';b=bytearray(64);b[:7]=b'\x7fELF\x02\x01\x01';b[16:20]=b'\x02\x00\xb7\x00';arm.write_bytes(b)
        mips=cls.base/'mips';mips.write_bytes(mips_header())
        cls.arm_hash=sha(arm);cls.mips_hash=sha(mips)
        cls.prepared=cls.base/'prepared'
        prep=subprocess.run(['python3',str(SCRIPT),'prepare','--repo',str(ROOT),'--commit',cls.commit,'--arm64',str(arm),'--mipsel',str(mips),'--arm64-sha256',cls.arm_hash,'--mipsel-sha256',cls.mips_hash,'--public-key',str(cls.public),'--public-key-sha256',sha(cls.public),'--output',str(cls.prepared)],capture_output=True,text=True,timeout=20)
        assert prep.returncode==0,prep.stderr
        cls.launcher_hash=sha(cls.prepared/'fresh-install.sh')
        sign(cls.prepared,cls.key)
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory(prefix='case-',dir=self.base);self.addCleanup(self.temp.cleanup)
        self.bundle=Path(self.temp.name)/'download';shutil.copytree(self.prepared,self.bundle)
    def verify(self,**changes):
        args={'repo':ROOT,'commit':self.commit,'expected-tree':self.tree,'bundle-root':self.bundle,'public-key':self.public,'public-key-sha256':sha(self.public),'arm64-sha256':self.arm_hash,'mipsel-sha256':self.mips_hash,'launcher-sha256':self.launcher_hash};args.update(changes)
        return subprocess.run(['python3',str(SCRIPT),'verify',*[piece for name,value in args.items() for piece in ('--'+name,str(value))]],capture_output=True,text=True,timeout=20)
    def denied(self,reason,**changes):
        result=self.verify(**changes);self.assertNotEqual(result.returncode,0,result.stdout);self.assertIn(reason,result.stderr);self.assertNotIn('OFFLINE FRESH ARTIFACT VERIFIED',result.stdout)
    def test_exact_signed_bundle_and_no_mutation(self):
        before={str(p.relative_to(self.bundle)):sha(p) for p in self.bundle.rglob('*') if p.is_file()}
        p=self.verify();self.assertEqual(p.returncode,0,p.stderr);self.assertIn('install_authorized=false; release_authorized=false',p.stdout)
        self.assertEqual(before,{str(p.relative_to(self.bundle)):sha(p) for p in self.bundle.rglob('*') if p.is_file()})
    def test_unsigned_refused(self):
        (self.bundle/'bundle/manifest.sig').unlink();self.denied('missing bundle entries')
    def test_wrong_signature(self):
        sign(self.bundle,self.other_key);self.denied('signature verification failed')
    def test_substituted_key(self):
        shutil.copyfile(self.other_public,self.bundle/'fresh-release.pem');sign(self.bundle,self.other_key);self.denied('bundled key differs')
    def test_wrong_independent_signer_pin(self):
        self.denied('independent public-key fingerprint mismatch',**{'public-key-sha256':'0'*64})
    def test_wrong_reviewed_tree(self):
        self.denied('reviewed source tree mismatch',**{'expected-tree':'0'*40})
    def test_edited_launcher_even_when_pin_unchanged(self):
        p=self.bundle/'fresh-install.sh';p.write_bytes(p.read_bytes()+b'\n# fixture edit\n');self.denied('launcher differs')
    def test_edited_launcher_with_edited_pin(self):
        p=self.bundle/'fresh-install.sh';p.write_bytes(p.read_bytes()+b'\n# fixture edit\n');self.denied('independent launcher fingerprint mismatch',**{'launcher-sha256':sha(p)})
    def test_script_signed_by_real_fixture_key_not_reviewed_bytes(self):
        p=self.bundle/'bundle/update.sh';p.write_bytes(p.read_bytes()+b'\n# fixture edit\n');rewrite_manifest(self.bundle);sign(self.bundle,self.key);self.denied('bundle scripts differ')
    def test_binary_signed_but_original_ledger_mismatch(self):
        p=self.bundle/'bundle/cudy-monitor-pro-aarch64';p.write_bytes(p.read_bytes()+b'X');rewrite_manifest(self.bundle);sign(self.bundle,self.key);self.denied('reviewed binary digest mismatch')
    def test_wrong_abi_with_signed_new_ledger(self):
        p=self.bundle/'bundle/cudy-monitor-pro-mipsel';b=bytearray(p.read_bytes());b[39]=0;p.write_bytes(b);rewrite_manifest(self.bundle);sign(self.bundle,self.key);self.denied('MIPSEL static',**{'mipsel-sha256':sha(p)})
    def test_extra_unsigned_entry(self):
        (self.bundle/'bundle/unlisted.txt').write_text('fixture');self.denied('unexpected or missing bundle entries')
    def test_extra_top_level_entry(self):
        (self.bundle/'unlisted.txt').write_text('fixture');self.denied('unexpected or missing bundle entries')
    def test_noncanonical_manifest_signed(self):
        p=self.bundle/'bundle/manifest.txt';p.write_bytes(p.read_bytes()+b'\n');sign(self.bundle,self.key);self.denied('exact canonical reviewed bytes')
    def test_symlink_rejected_even_same_bytes(self):
        p=self.bundle/'bundle/detect-lan.sh';p.unlink();p.symlink_to(self.prepared/'bundle/detect-lan.sh');self.denied('unsafe asset')
    def test_symlink_directory_rejected(self):
        linked=Path(self.temp.name)/'linked';linked.symlink_to(self.bundle,target_is_directory=True);self.denied('unsafe bundle directory',**{'bundle-root':linked})
    def test_bad_evidence_weak_signer(self):
        key,pub=make_signer(Path(self.temp.name),'weak',1024)
        weak=Path(self.temp.name)/'weak-bundle';arm=self.prepared/'bundle'/FILES[0];mips=self.prepared/'bundle'/FILES[1]
        prep=subprocess.run(['python3',str(SCRIPT),'prepare','--repo',str(ROOT),'--commit',self.commit,'--arm64',str(arm),'--mipsel',str(mips),'--arm64-sha256',self.arm_hash,'--mipsel-sha256',self.mips_hash,'--public-key',str(pub),'--public-key-sha256',sha(pub),'--output',str(weak)],capture_output=True,text=True,timeout=20)
        self.assertEqual(prep.returncode,0,prep.stderr);sign(weak,key);self.denied('unsupported RSA signer',**{'bundle-root':weak,'public-key':pub,'public-key-sha256':sha(pub),'launcher-sha256':sha(weak/'fresh-install.sh')})

if __name__=='__main__':unittest.main(verbosity=2)
