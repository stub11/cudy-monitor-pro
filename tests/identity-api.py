#!/usr/bin/env python3
"""Synthetic identity contract; only a loopback debug server and fixture files."""
import json, os, pathlib, socket, subprocess, sys, tempfile, time, urllib.request
binary=pathlib.Path(sys.argv[1] if len(sys.argv)>1 else 'cudy-monitor/target/debug/cudy-monitor-pro').resolve()
with tempfile.TemporaryDirectory(prefix='monitor-identity-api-') as tmp:
    root=pathlib.Path(tmp)
    def put(path,data):
        file=root/path.lstrip('/');file.parent.mkdir(parents=True,exist_ok=True);file.write_bytes(data);return file
    def elf(bits, endian, machine):
        raw=bytearray(20);raw[:4]=b'\x7fELF';raw[4:7]=bytes([bits,endian,1]);raw[18:20]=machine.to_bytes(2,'little' if endian==1 else 'big');return raw
    os_release=put('/etc/os-release',b'ID=keeneticos\nNAME=KeeneticOS\nVERSION_ID=5.1.8\n')
    model=put('/proc/device-tree/model',b'Cudy WBR3000UAX\0')
    busybox=put('/bin/busybox',elf(2,1,183))
    with socket.socket() as sock:
        sock.bind(('127.0.0.1',0));port=sock.getsockname()[1]
    url=f'http://127.0.0.1:{port}'
    env=dict(os.environ,CUDY_MONITOR_BIND=f'127.0.0.1:{port}',CUDY_MONITOR_TELEMETRY_FIXTURE=str(root),CUDY_MONITOR_AUTH_FILE=str(root/'auth'),CUDY_MONITOR_SERVICE_ACTIONS='0',CUDY_MONITOR_UPDATE_ACTIONS='0',CUDY_MONITOR_NATIVE_APK='0')
    proc=subprocess.Popen([str(binary)],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    def get():
        with urllib.request.urlopen(url+'/api/status',timeout=6) as r: return json.load(r)
    def val(x,key): return x['identity'][key]['value']
    try:
        for _ in range(40):
            try: initial=get();break
            except OSError: time.sleep(.1)
        else: raise AssertionError('local debug server did not start')
        assert initial['model']=='Cudy WBR3000UAX' and initial['platform']=='KeeneticOS'
        assert initial['identity']['schema_version']==1 and initial['identity']['sample_age_sec']<=1
        assert val(initial,'firmware_version')=='5.1.8' and val(initial,'architecture')=='ARM64' and val(initial,'userland_abi')=='arm64-le'
        assert not initial['auth_enabled'] and not initial['update_actions_enabled'] and not initial['service_actions_enabled']
        ow=put('/etc/openwrt_release',b"DISTRIB_ID='OpenWrt'\nDISTRIB_RELEASE='25.12.6'\nDISTRIB_TARGET='ramips/mt7621'\nDISTRIB_ARCH='mipsel_24kc'\n")
        conflict=get();assert conflict['identity']['platform']['availability']=='conflict' and conflict['platform']=='Unknown platform'
        os_release.write_bytes(b'ID=openwrt\nNAME=OpenWrt\n');sysmodel=put('/tmp/sysinfo/model',b'Netis N6\n');busybox.write_bytes(elf(1,1,8))
        netis=get();assert netis['model']=='Netis N6' and netis['platform']=='OpenWrt'
        assert val(netis,'architecture')=='MIPSEL' and val(netis,'userland_abi')=='mipsel-32' and val(netis,'package_arch')=='mipsel_24kc'
        assert val(netis,'firmware_target')=='ramips/mt7621' and val(netis,'firmware_version')=='25.12.6'
        for path in (ow,os_release,sysmodel,model,busybox): path.unlink()
        missing=get();assert missing['model']=='Unknown device' and missing['platform']=='Unknown platform'
        assert val(missing,'architecture') is None and val(missing,'userland_abi') is None and val(missing,'installation') is None
        assert val(missing,'monitor_abi') is not None # build identity must not be used as hardware evidence
        print('PASS identity API: Cudy ARM64, Netis N6 MIPSEL, conflicting metadata, missing evidence, backward strings, action guards')
    finally: proc.terminate();proc.wait(timeout=10)
