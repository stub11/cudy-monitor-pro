#!/usr/bin/env python3
"""Actual loopback HTTP C4 access-denial and token regressions (no fake LAN proof)."""
import json, os, pathlib, socket, subprocess, sys, tempfile, time, urllib.error, urllib.request
binary=pathlib.Path(sys.argv[1] if len(sys.argv)>1 else 'cudy-monitor/target/debug/cudy-monitor-pro').resolve()
with tempfile.TemporaryDirectory(prefix='monitor-c4-policy-') as tmp:
    root=pathlib.Path(tmp)
    with socket.socket() as sock:
        sock.bind(('127.0.0.1',0));port=sock.getsockname()[1]
    url=f'http://127.0.0.1:{port}';authority=f'127.0.0.1:{port}'
    env=dict(os.environ,CUDY_MONITOR_BIND=authority,CUDY_MONITOR_NATIVE_APK='1',CUDY_MONITOR_TELEMETRY_FIXTURE=str(root),CUDY_MONITOR_AUTH_FILE=str(root/'auth'),CUDY_MONITOR_SERVICE_DIR=str(root/'init'),CUDY_MONITOR_SERVICE_ACTIONS='0',CUDY_MONITOR_UPDATE_ACTIONS='0')
    (root/'init').mkdir();(root/'proc/net').mkdir(parents=True)
    (root/'proc/net/arp').write_text('IP address       HW type     Flags       HW address            Mask     Device\n')
    proc=subprocess.Popen([str(binary)],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    def request(path,headers=None,method='GET'):
        req=urllib.request.Request(url+path,headers=headers or {},method=method)
        try:
            with urllib.request.urlopen(req,timeout=5) as r:return r.status,r.read()
        except urllib.error.HTTPError as error:return error.code,error.read()
    def raw_status(method,path,headers):
        wire=(f"{method} {path} HTTP/1.1\r\nHost: {authority}\r\n"+headers+"\r\n").encode("ascii")
        with socket.create_connection(('127.0.0.1',port),timeout=4) as connection:
            connection.sendall(wire);line=connection.makefile('rb').readline(128)
        return int(line.split()[1])
    def expect(code,path,**kwargs):
        status,body=request(path,**kwargs);assert status==code,(status,code,path)
        return json.loads(body)
    try:
        for _ in range(50):
            try:
                if request('/health')[0]==200:break
            except OSError:time.sleep(.1)
        status=expect(200,'/api/status')
        assert status['access_mode']=='local_maintenance' and status['auth_enabled'] is False
        assert status['device_inventory_access']=='requires_auth' and status['device_inventory_access_mode']=='denied'
        assert status['local_controls_available'] is False and status['local_nonce_required'] is False
        expect(403,'/api/local/session',headers={'X-Monitor-Local-Client':'1'})
        expect(403,'/api/local/prepare',method='POST',headers={'Origin':url,'X-Monitor-Action':'prepare','X-Monitor-Local-Session':'0'*64,'X-Monitor-Prepare-Target':'/api/auth/enable'})
        assert expect(403,'/api/devices')['reason']=='lan_unverified'
        expect(403,'/api/logs?source=system')
        expect(403,'/api/service/sample/logs')
        expect(403,'/api/update/check')
        expect(403,'/api/update/rollback-check')
        for headers in ({'Host':'rebinding.invalid'},{'Forwarded':'for=192.0.2.20'},{'X-Forwarded-For':'192.0.2.20'},{'Origin':'http://evil.invalid'},{'Sec-Fetch-Site':'cross-site'}):
            expect(403,'/api/status',headers=headers)
            expect(403,'/api/devices',headers=headers)
        for malformed in ('Origin:\r\n','X-Forwarded:\r\n',' Forwarded: spoof\r\n','X-Forwarded-For : spoof\r\n','Host: rebinding.invalid\r\n','X-Monitor-Page-Origin:\r\n'):
            assert raw_status('GET','/api/status',malformed)==403
        expect(403,'/api/update/apply',method='POST',headers={'Origin':url,'X-Monitor-Action':'apply'})
        expect(403,'/api/update/rollback?current=1.3.1&previous=1.3.0',method='POST',headers={'Origin':url,'X-Monitor-Action':'rollback'})
        token=subprocess.check_output([str(binary),'--enable-auth'],env=env,text=True).strip()
        expect(401,'/api/devices');expect(401,'/api/status')
        auth={'X-Monitor-Token':token}
        status=expect(200,'/api/status',headers=auth);assert status['access_mode']=='authenticated';assert status['device_inventory_access_mode']=='authenticated'
        assert status['local_controls_available'] is False and status['local_nonce_required'] is False
        expect(403,'/api/local/session',headers={**auth,'X-Monitor-Local-Client':'1'})
        devices=expect(200,'/api/devices',headers=auth);assert devices['devices']==[] and devices['access_mode']=='authenticated'
        # Authenticated POST still requires strict header syntax and cannot be
        # smuggled via explicit-empty Origin or proxy headers.
        assert raw_status('POST','/api/auth/disable',f'Origin:\r\nX-Monitor-Page-Origin: {url}\r\nX-Monitor-Action: auth-disable\r\nX-Monitor-Token: {token}\r\n')==403
        assert raw_status('POST','/api/auth/disable',f'Origin: {url}\r\nX-Forwarded: spoof\r\nX-Monitor-Action: auth-disable\r\nX-Monitor-Token: {token}\r\n')==403

        expect(200,'/api/auth/disable',method='POST',headers={**auth,'Origin':url,'X-Monitor-Action':'auth-disable'})
        expect(403,'/api/devices')
        expect(403,'/api/auth/enable',method='POST',headers={'Origin':url,'X-Monitor-Action':'auth-enable'})
        print('PASS C4 loopback maintenance only, deny rebinding/forwarded/cross-site, no-key private and mutation denial, valid token remote path retained; loopback cannot mint local nonce')
    finally:proc.terminate();proc.wait(timeout=10)
