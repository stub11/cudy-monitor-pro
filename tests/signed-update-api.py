#!/usr/bin/env python3
"""Actual loopback debug-only safe negative signed update gate; no real updater.
The synthetic script writes a marker only if the protected apply is invoked.
Every tested POST must be rejected before invoking that fixture action.
"""
import json, os, pathlib, shlex, socket, subprocess, sys, tempfile, time, urllib.error, urllib.request
binary=pathlib.Path(sys.argv[1] if len(sys.argv)>1 else 'cudy-monitor/target/debug/cudy-monitor-pro').resolve()
with tempfile.TemporaryDirectory(prefix='monitor-signed-update-') as tmp:
    root=pathlib.Path(tmp); folder=root/'opt/share/cudy-monitor';folder.mkdir(parents=True)
    updater=folder/'update.sh';marker=folder/'update.protocol';meta=folder/'fixture-target';applied=folder/'unexpected-apply';rollback_meta=folder/'fixture-rollback-target';rolled=folder/'unexpected-rollback'
    current=subprocess.check_output([str(binary),'--version'],text=True).strip().split()[-1]
    major,minor,patch=map(int,current.split('.'));newer=f'{major}.{minor}.{patch+1}';other=f'{major}.{minor}.{patch+2}';previous=f'{major}.{minor-1}.99' if minor else '0.0.1';other_previous='0.0.0'
    def script(wrong_protocol=False):
        proto='legacy' if wrong_protocol else 'monitor-signed-inbox-v1'
        updater.write_text('#!/bin/sh\n# monitor-signed-inbox-v1 fixture only\nbase='+shlex.quote(str(folder))+'\ncase "$1" in\n--protocol) printf \'%s\\n\' '+proto+';;\n--check) cat "$base/fixture-target";;\n--rollback-check) cat "$base/fixture-rollback-target";;\n--apply) printf executed > "$base/unexpected-apply";;\n--rollback) printf executed > "$base/unexpected-rollback";;\n*) exit 1;;\nesac\n');updater.chmod(0o700)
    script(); meta.write_text(newer+' '+current+'\n');rollback_meta.write_text(previous+' '+current+'\n')
    with socket.socket() as sock:
        sock.bind(('127.0.0.1',0));port=sock.getsockname()[1]
    authority=f'127.0.0.1:{port}';url=f'http://{authority}'
    env=dict(os.environ,CUDY_MONITOR_BIND=authority,CUDY_MONITOR_NATIVE_APK='0',CUDY_MONITOR_TELEMETRY_FIXTURE=str(root),CUDY_MONITOR_AUTH_FILE=str(root/'auth'),CUDY_MONITOR_SERVICE_DIR=str(root/'init'),CUDY_MONITOR_UPDATE_ACTIONS='1',CUDY_MONITOR_SERVICE_ACTIONS='0')
    (root/'init').mkdir();token=subprocess.check_output([str(binary),'--enable-auth'],env=env,text=True).strip();auth={'X-Monitor-Token':token}
    proc=subprocess.Popen([str(binary)],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    def request(method,path,want):
        action='rollback' if path.startswith('/api/update/rollback') else 'apply'
        req=urllib.request.Request(url+path,method=method,headers={**auth,**({'Origin':url,'X-Monitor-Action':action} if method=='POST' else {})})
        try:
            with urllib.request.urlopen(req,timeout=12) as result:code=result.status;data=result.read()
        except urllib.error.HTTPError as error:code=error.code;data=error.read()
        assert code==want,(path,code,want)
        return json.loads(data)
    try:
        for _ in range(60):
            try:
                with urllib.request.urlopen(url+'/health',timeout=1) as r:
                    if r.status==200:break
            except OSError:time.sleep(.1)
        # Legacy file alone is never permission to apply or check unsigned data.
        assert request('GET','/api/status',200)['update_actions_enabled'] is False
        request('GET','/api/update/check',503);request('POST','/api/update/apply?version='+newer,403)
        request('GET','/api/update/rollback-check',503);request('POST',f'/api/update/rollback?current={current}&previous={previous}',403)
        marker.write_text('monitor-signed-inbox-v1\n');marker.chmod(0o600)
        script(wrong_protocol=True);request('GET','/api/update/check',503);request('POST','/api/update/apply?version='+newer,409)
        request('GET','/api/update/rollback-check',503);request('POST',f'/api/update/rollback?current={current}&previous={previous}',409)
        script();available=request('GET','/api/update/check',200)
        assert available['verified'] is True and available['available'] is True and available['latest']==newer
        assert request('GET','/api/status',200)['update_actions_enabled'] is True
        # A replacement signed candidate of another version between displayed
        # check and confirmed apply MUST NOT become the applied target.
        meta.write_text(other+' '+current+'\n')
        request('POST','/api/update/apply?version='+newer,409)
        for bad in ['/api/update/apply',f'/api/update/apply?version={major}.0{minor}.{patch+1}','/api/update/apply?version='+other+'&extra=1']:
            request('POST',bad,400)
        meta.write_text(other+' 0.0.0\n');mismatch=request('GET','/api/update/check',200)
        assert mismatch['restart_required'] is True and mismatch['available'] is False
        request('POST','/api/update/apply?version='+other,409)
        meta.write_text(other+' '+current+' invalid\n');request('GET','/api/update/check',503)
        # Exact signed previous/current pair is displayed before a rollback.
        found=request('GET','/api/update/rollback-check',200)
        assert found['verified'] is True and found['available'] is True and found['previous']==previous and found['current']==current
        rollback_meta.write_text(other_previous+' '+current+'\n')
        request('POST',f'/api/update/rollback?current={current}&previous={previous}',409)
        for bad in ['/api/update/rollback',f'/api/update/rollback?previous={other_previous}&current={current}',f'/api/update/rollback?current={current}&previous={current}',f'/api/update/rollback?current={current}&previous={other_previous}&extra=1']:
            request('POST',bad,400)
        rollback_meta.write_text(other_previous+' '+newer+'\n')
        mismatch=request('GET','/api/update/rollback-check',200);assert mismatch['available'] is False
        request('POST',f'/api/update/rollback?current={newer}&previous={other_previous}',409)
        rollback_meta.write_text(current+' '+current+'\n');request('GET','/api/update/rollback-check',503)
        assert not rolled.exists(),'rejected request spawned synthetic rollback'
        print('PASS signed rollback exact displayed pair mismatch, malformed target, running version mismatch, previous generation unavailable, no fixture rollback')
        marker.unlink();request('POST','/api/update/apply?version='+other,403);request('POST',f'/api/update/rollback?current={current}&previous={previous}',403)
        assert not applied.exists(),'rejected request spawned synthetic apply'
        print('PASS signed update protocol absent/invalid, exact displayed version mismatch, malformed target, running version mismatch, signed metadata invalid, no fixture apply')
    finally:proc.terminate();proc.wait(timeout=10)
