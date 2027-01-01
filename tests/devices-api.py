#!/usr/bin/env python3
"""Authenticated device inventory: isolated synthetic RFC5737/MAC fixtures only."""
import json, os, pathlib, socket, subprocess, sys, tempfile, time, urllib.error, urllib.request
binary=pathlib.Path(sys.argv[1] if len(sys.argv)>1 else 'cudy-monitor/target/debug/cudy-monitor-pro').resolve()
with tempfile.TemporaryDirectory(prefix='monitor-private-devices-') as tmp:
    root=pathlib.Path(tmp)
    def write(path,text):
        target=root/path.lstrip('/')
        target.parent.mkdir(parents=True,exist_ok=True)
        target.write_text(text)
    header='IP address       HW type     Flags       HW address            Mask     Device\n'
    write('/proc/net/arp',header+'192.0.2.21 0x1 0x2 02:00:00:00:00:21 * br-test\n192.0.2.23 0x1 0x6 02:00:00:00:00:23 * uplink\n')
    now=int(time.time())
    def leases(name):
        write('/tmp/dhcp.leases',f'{now+3600} 02:00:00:00:00:21 192.0.2.21 {name} *\n{now+3600} 02:00:00:00:00:22 192.0.2.22 fixture-lease-only *\n{now-100} 02:00:00:00:00:24 192.0.2.24 expired-sample *\n')
    leases('not_read_before_auth')
    write('/proc/net/route','Iface Destination Gateway Flags RefCnt Use Metric Mask MTU Window IRTT\nuplink 00000000 010200C0 0003 0 0 1 00000000 0 0 0\n')
    for n in ('br-test','uplink','eth-test'):
        write(f'/sys/class/net/{n}/operstate','up')
        write(f'/sys/class/net/{n}/carrier','1')
    (root/'sys/class/net/eth-test/master').symlink_to('../br-test')
    with socket.socket() as sock:
        sock.bind(('127.0.0.1',0));port=sock.getsockname()[1]
    url=f'http://127.0.0.1:{port}'
    env=dict(os.environ,CUDY_MONITOR_BIND=f'127.0.0.1:{port}',CUDY_MONITOR_NATIVE_APK='1',
             CUDY_MONITOR_TELEMETRY_FIXTURE=str(root), CUDY_MONITOR_AUTH_FILE=str(root/'auth'),
             CUDY_MONITOR_SERVICE_DIR=str(root/'init'),CUDY_MONITOR_SERVICE_ACTIONS='0',CUDY_MONITOR_UPDATE_ACTIONS='0')
    (root/'init').mkdir()
    proc=subprocess.Popen([str(binary)],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    def request(path,token=None,method='GET',action=None):
        headers={}
        if token:headers['X-Monitor-Token']=token
        if action:headers.update({'Origin':url,'X-Monitor-Action':action})
        req=urllib.request.Request(url+path,method=method,headers=headers)
        try:
            with urllib.request.urlopen(req,timeout=5) as response:
                return response.status,response.read()
        except urllib.error.HTTPError as error:
            return error.code,error.read()
    def expect(code,path,**kwargs):
        status,body=request(path,**kwargs)
        assert status==code,(status,code,path) # never include raw client values in failure output
        return json.loads(body)
    def private_absent(value):
        s=json.dumps(value)
        for marker in ('192.0.2.21','02:00:00:00:00:21','fixture-phone','fixture-lease-only','not_read_before_auth'):
            assert marker not in s,'private fixture data escaped inventory endpoint'
    try:
        for i in range(40):
            try:
                if request('/health')[0]==200:break
            except OSError:time.sleep(.1)
        status=expect(200,'/api/status')
        assert status['device_inventory_access']=='requires_auth' and not status['auth_enabled']
        private_absent(status)
        denied=expect(403,'/api/devices')
        assert 'authorization' in denied['error'];private_absent(denied)
        # Changing the file before authentication proves the denied request did not
        # pre-populate the detailed inventory cache.
        leases('fixture-phone')
        token=subprocess.check_output([str(binary),'--enable-auth'],env=env,text=True).strip()
        assert len(token)==64
        expect(401,'/api/devices')
        expect(401,'/api/devices',token='not-a-token')
        status=expect(200,'/api/status',token=token);assert status['device_inventory_access']=='available'
        private_absent(status)
        data=expect(200,'/api/devices',token=token)
        assert data['schema_version']==1 and data['availability']=='ok' and data['sample_age_sec']<=15
        assert data['sources']=={'arp':'ok','dhcp':'ok','interfaces':'ok','wifi':'unavailable','ndm':'unavailable'}
        rows={r['mac']:r for r in data['devices']}
        assert len(rows)==3
        phone=rows['02:00:00:00:00:21'];assert phone['hostname']=='fixture-phone' and phone['hostname_source']=='dhcp_lease'
        assert phone['presence']=='neighbor_cached' and phone['last_seen_sec'] is None
        assert len(phone['addresses'])==2 and phone['identity']=='hostname_reported'
        assert phone['lease_expires_sec']>now
        tablet=rows['02:00:00:00:00:22'];assert tablet['presence']=='lease_only' and tablet['interfaces']==[]
        gateway=rows['02:00:00:00:00:23'];assert gateway['hostname'] is None and gateway['interfaces'][0]['scope']=='default_route'
        assert all(r['id'].startswith('peer:') and r['mac'] not in r['id'] for r in rows.values())
        nodes={n['id']:n for n in data['topology']['nodes']}
        links=data['topology']['links']
        assert nodes[phone['id']]['label']=='fixture-phone'
        assert any(l['relation']=='kernel_master' and l['source']=='kernel_master' for l in links)
        assert not any(l['to']==tablet['id'] for l in links)
        assert all(l['from'] in nodes and l['to'] in nodes and l['state']=='observed' for l in links)
        private_absent(expect(200,'/api/logs',token=token))
        leases('fixture-phone-renamed')
        cached=expect(200,'/api/devices',token=token)
        assert next(r for r in cached['devices'] if r['id']==phone['id'])['hostname']=='fixture-phone'
        expect(200,'/api/auth/disable',token=token,method='POST',action='auth-disable')
        expect(403,'/api/devices',token=token)
        private_absent(expect(200,'/api/status'))
        token2=subprocess.check_output([str(binary),'--enable-auth'],env=env,text=True).strip()
        renewed=expect(200,'/api/devices',token=token2)
        assert next(r for r in renewed['devices'] if r['id']==phone['id'])['hostname']=='fixture-phone-renamed'
        # Break the enabled credential on disk. Neither stale key nor anonymous
        # access may disclose the cached private inventory.
        (root/'auth').write_text('malformed')
        private_absent(expect(503,'/api/devices',token=token2))
        private_absent(expect(503,'/api/devices'))
        print('PASS authenticated passive device HTTP inventory, names/lease vs ARP provenance, topology relations, bounded cache, no data leakage, deny/purge on auth loss')
    finally:
        proc.terminate();proc.wait(timeout=10)
