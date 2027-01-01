#!/usr/bin/env python3
"""Synthetic ADB JSON validator regressions; real SDK artifact tested separately."""
import copy
import importlib.util
from pathlib import Path
import sys
sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('metadata_gate', ROOT / 'scripts/inspect-openwrt-apk-metadata.py')
m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)
acl = lambda mode: {'mode': mode, 'user': 'root', 'group': 'root'}
info = {'name':'cudy-monitor-pro','version':'1.3.0-r1','arch':'aarch64_cortex-a53','depends':['libc'],'provides':['cudy-monitor-pro-any'],'hashes':'fixture','description':'fixture','license':'MIT','origin':'fixture','maintainer':'fixture','url':'fixture','installed-size':100}
script = '#!/bin/sh\n[ -n "$IPKG_INSTROOT" ] && exit 0\nif [ ! -e /etc/cudy-monitor-pro/bind ]; then\nLAN_IP=$(/usr/bin/cudy-monitor-pro --home-lan-detect native)\nfi\n'
paths = []
for d in sorted(m.DIRS):
    p = {'acl':acl(0o755)}
    if d: p['name'] = d
    files = [{'name':Path(f).name,'acl':acl(mode),'size':100,'mtime':1,'hash':'a'*64} for f,mode in m.FILES.items() if str(Path(f).parent)==d]
    if files: p['files']=files
    paths.append(p)
base={'info':info,'paths':paths,'scripts':{'post-install':script,'post-upgrade':script,'pre-deinstall':'#!/bin/sh\n[ -n "$IPKG_INSTROOT" ] && exit 0\n'}}
assert m.validate(base,'1.3.0-r1','aarch64_cortex-a53')['install_authorized'] is False
cases=[]
for k,v in [('arch','mipsel_24kc'),('version','1.2.30-r1'),('depends',['libc','unrelated']),('provides',['cudy-monitor-pro-any','other']),('replaces',['other'])]:
    x=copy.deepcopy(base);x['info'][k]=v;cases.append(x)
x=copy.deepcopy(base);x['paths'].append(copy.deepcopy(x['paths'][-1]));cases.append(x)
x=copy.deepcopy(base);x['paths'][-1]['files'][0]['acl']['mode']=0o777;cases.append(x)
x=copy.deepcopy(base);x['paths'][-1]['files'][0]['name']='other.sh';cases.append(x)
x=copy.deepcopy(base);x['scripts']['post-install']=script.replace('LAN_IP=$(', 'LAN_IP=$$(');cases.append(x)
x=copy.deepcopy(base);x['scripts']['post-install']=script.replace('/usr/bin/cudy-monitor-pro --home-lan-detect native','/bin/sh /usr/share/cudy-monitor-pro/detect-lan.sh detect');cases.append(x)
x=copy.deepcopy(base);x['scripts']['pre-deinstall']=x['scripts']['pre-deinstall'].replace('$IPKG_INSTROOT','$$IPKG_INSTROOT');cases.append(x)
x=copy.deepcopy(base);x['scripts']['post-upgrade']+='if grep -qx "127.0.0.1:8237" /etc/cudy-monitor-pro/bind; then :; fi\n';cases.append(x)
x=copy.deepcopy(base);x['scripts']['extra']='#!/bin/sh\n';cases.append(x)
for i,x in enumerate(cases):
    try: m.validate(x,'1.3.0-r1','aarch64_cortex-a53')
    except ValueError: continue
    raise AssertionError(f'negative metadata case {i} accepted')
print(f'PASS {len(cases)+1} metadata validator cases (synthetic JSON, no native install)')
