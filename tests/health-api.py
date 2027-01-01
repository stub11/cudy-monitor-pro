#!/usr/bin/env python3
"""Read-only, isolated debug HTTP regression of own metrics and health alerts."""
import json, os, pathlib, socket, subprocess, sys, tempfile, time, urllib.request
binary=pathlib.Path(sys.argv[1] if len(sys.argv)>1 else 'cudy-monitor/target/debug/cudy-monitor-pro').resolve()
with tempfile.TemporaryDirectory(prefix='monitor-health-') as tmp:
    root=pathlib.Path(tmp)
    def write(path,text):
        target=root/path.lstrip('/')
        target.parent.mkdir(parents=True,exist_ok=True)
        target.write_text(text)
    def cpu(user,idle):
        write('/proc/stat',f'cpu {user} 0 0 {idle} 0 0 0 0\ncpu0 {user} 0 0 {idle} 0 0 0 0\n')
    def mem(available):
        write('/proc/meminfo',f'MemTotal: 1048576 kB\nMemAvailable: {available} kB\n')
    def own_ticks(ticks):
        fields=['S']+['0']*12
        fields[11]=str(ticks)
        write('/proc/self/stat','101 (fixture monitor) '+' '.join(fields)+'\n')
    cpu(10,90);mem(1048576);own_ticks(10)
    write('/proc/self/status','VmRSS: 0 kB\n')
    write('/proc/self/exe','sample executable 123')
    write('/proc/monitor-df','fs 10240 0 10240 0% /overlay\n')
    with socket.socket() as sock:
        sock.bind(('127.0.0.1',0));port=sock.getsockname()[1]
    url=f'http://127.0.0.1:{port}'
    env=dict(os.environ,CUDY_MONITOR_BIND=f'127.0.0.1:{port}',CUDY_MONITOR_NATIVE_APK='1',
             CUDY_MONITOR_TELEMETRY_FIXTURE=str(root), CUDY_MONITOR_AUTH_FILE=str(root/'auth'),
             CUDY_MONITOR_SERVICE_DIR=str(root/'init'),CUDY_MONITOR_SERVICE_ACTIONS='0')
    (root/'init').mkdir()
    proc=subprocess.Popen([str(binary)],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    def get():
        with urllib.request.urlopen(url+'/api/status',timeout=4) as response:
            return json.load(response)
    def until(check,timeout=10):
        deadline=time.monotonic()+timeout
        last=None
        while time.monotonic()<deadline:
            try:
                last=get()
                if check(last):return last
            except OSError:
                pass
            time.sleep(.1)
        raise AssertionError(last)
    def alert(d,kind):
        return next((a for a in d['alerts']['items'] if a['kind']==kind),None)
    try:
        boot=until(lambda d:d['monitor_resources']['quality']['cpu']=='warming')
        own=boot['monitor_resources']
        assert own['cpu_pct'] is None and own['rss_mb']==0 and own['disk_bytes']==len('sample executable 123')
        assert own['package_bytes'] is None and own['data_bytes'] is None and own['logs_bytes'] is None
        assert own['disk_scope']=='running_executable_logical_bytes'
        assert boot['alerts']['items']==[] and boot['alerts']['checks']['dns']=='unavailable'
        cpu(10,190)
        zero=until(lambda d:d['monitor_resources']['quality']['cpu']=='ok')
        assert zero['monitor_resources']['cpu_pct']==0 and zero['monitor_resources']['rss_mb']==0
        assert zero['alerts']['items']==[]
        # First high memory sample is not an alert. Enter confirmed state after two.
        mem(1);cpu(105,195);own_ticks(15)
        first=until(lambda d:d['telemetry']['sample_sec']>zero['telemetry']['sample_sec'])
        assert alert(first,'high_ram') is None
        assert first['monitor_resources']['cpu_pct']==5
        cpu(200,200);own_ticks(20)
        active=until(lambda d:alert(d,'high_ram') and alert(d,'high_ram')['state']=='active')
        assert alert(active,'high_ram')['count']==1
        assert alert(active,'high_ram')['evidence']['value_pct']>90
        assert alert(active,'high_cpu') and alert(active,'high_cpu')['state']=='active'
        # Missing source isn't a recovery and doesn't increment incident count.
        (root/'proc/meminfo').unlink();(root/'proc/self/status').unlink();(root/'proc/self/exe').unlink()
        unknown=until(lambda d:alert(d,'high_ram')['state']=='unconfirmed')
        assert unknown['monitor_resources']['rss_mb'] is None and unknown['monitor_resources']['disk_bytes'] is None
        assert alert(unknown,'high_ram')['count']==1
        assert alert(unknown,'high_ram')['evidence']['value_pct'] is None
        # Since storage load was sampled from df, one new high sample does not
        # confirm an incident. Two distinct 10-second observations required.
        write('/proc/monitor-df','fs 10240 10000 240 98% /overlay\n')
        mem(1048576)
        low=until(lambda d:alert(d,'high_ram')['state']=='recovered')
        assert alert(low,'high_ram')['count']==1
        disk=until(lambda d:alert(d,'high_storage') and alert(d,'high_storage')['state']=='active',timeout=25)
        assert alert(disk,'high_storage')['count']==1
        assert alert(disk,'high_storage')['source']=='df -Pk /overlay'
        assert alert(disk,'high_storage')['evidence']['value_pct']>90
        assert len(disk['alerts']['items'])<=3
        assert disk['alerts']['checks']['wan']=='unavailable' and disk['alerts']['checks']['logs']=='unavailable'
        print('PASS own CPU warming/zero/5%, RSS and executable zero/null; typed alerts debounce/recovery/unconfirmed, distinct disk samples, bounded list, DNS/WAN/log unavailable')
    finally:
        proc.terminate();proc.wait(timeout=10)
