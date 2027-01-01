#!/usr/bin/env python3
"""Synthetic loopback debug diagnostic feed; no host journal/router/network probes."""
import json,os,pathlib,socket,subprocess,sys,tempfile,time,urllib.request,urllib.error
binary=pathlib.Path(sys.argv[1] if len(sys.argv)>1 else 'cudy-monitor/target/debug/cudy-monitor-pro').resolve()
with tempfile.TemporaryDirectory(prefix='monitor-diag-') as tmp:
    root=pathlib.Path(tmp); (root/'proc').mkdir(); (root/'init').mkdir()
    log=root/'proc/monitor-diagnostics-log'; route=root/'proc/net/route';route.parent.mkdir()
    header='Iface Destination Gateway Flags RefCnt Use Metric Mask MTU Window IRTT\n'
    route.write_text(header+'fixturewan 00000000 00000000 0001 0 0 1 00000000 0 0 0\n')
    a='daemon.err dnsmasq: synthetic prior message';b='daemon.err dnsmasq: synthetic prior other'
    log.write_text(a+'\n'+b+'\n')
    with socket.socket() as sock:
        sock.bind(('127.0.0.1',0));port=sock.getsockname()[1]
    url=f'http://127.0.0.1:{port}/api/status';env=dict(os.environ,CUDY_MONITOR_BIND=f'127.0.0.1:{port}',CUDY_MONITOR_NATIVE_APK='1',CUDY_MONITOR_TELEMETRY_FIXTURE=str(root),CUDY_MONITOR_AUTH_FILE=str(root/'auth'),CUDY_MONITOR_SERVICE_DIR=str(root/'init'),CUDY_MONITOR_SERVICE_ACTIONS='0')
    proc=subprocess.Popen([str(binary)],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    def get():
        with urllib.request.urlopen(url,timeout=4) as r:return json.load(r)['alerts']
    def until(check):
        for _ in range(100):
            try:
                x=get()
                if check(x):return x
            except OSError:pass
            time.sleep(.1)
        raise AssertionError('condition not met')
    def item(data):return next((x for x in data['items'] if x['kind']=='reported_dns_errors'),None)
    try:
        v=until(lambda x:x['diagnostics']['logs']['quality']=='ok');assert item(v) is None
        assert v['diagnostics']['wan']['main_ipv4_default_route']=='present';assert v['diagnostics']['wan']['internet_reachability']=='unavailable';assert v['diagnostics']['dns']['reachability']=='unavailable'
        log.write_text(a+'\n'+b+'\n'+a+'\n'+b+'\n');v=until(lambda x:item(x) and item(x)['state']=='active');assert item(v)['count']==2
        assert 'synthetic prior' not in json.dumps(v);assert v['checks']['dns']=='reported_errors'
        route.write_text(header);assert until(lambda x:x['diagnostics']['wan']['main_ipv4_default_route']=='missing')['diagnostics']['wan']['internet_reachability']=='unavailable'
        route.unlink();assert until(lambda x:x['diagnostics']['wan']['main_ipv4_default_route']=='unavailable')['diagnostics']['wan']['internet_reachability']=='unavailable'
        log.unlink();v=until(lambda x:x['diagnostics']['logs']['quality']=='unavailable');assert item(v)['state']=='unconfirmed';assert v['checks']['dns']=='unavailable'
        print('PASS typed journal baseline/delta, no raw message, missing/unavailable route, DNS observed errors vs reachability, unavailable source not recovery')
    finally:proc.terminate();proc.wait(timeout=10)
