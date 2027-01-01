#!/usr/bin/env python3
"""Actual local HTTP telemetry regression on debug-only synthetic kernel sources."""
import json, os, pathlib, socket, subprocess, sys, tempfile, time, urllib.request
binary = pathlib.Path(sys.argv[1] if len(sys.argv)>1 else 'cudy-monitor/target/debug/cudy-monitor-pro').resolve()
with tempfile.TemporaryDirectory(prefix='monitor-telemetry-') as tmp:
    root = pathlib.Path(tmp)
    def write(path, text):
        target=root/path.lstrip('/')
        target.parent.mkdir(parents=True,exist_ok=True)
        target.write_text(text)
    write('/proc/stat','cpu 10 0 0 90 0 0 0 0\ncpu0 10 0 0 90 0 0 0 0\n')
    write('/proc/meminfo','MemTotal: 1048576 kB\nMemAvailable: 1048576 kB\nCached: 0 kB\n')
    write('/proc/uptime','0 0\n')
    write('/proc/sys/net/netfilter/nf_conntrack_count','0')
    write('/proc/sys/net/netfilter/nf_conntrack_max','100')
    with socket.socket() as sock:
        sock.bind(('127.0.0.1',0))
        port=sock.getsockname()[1]
    url=f'http://127.0.0.1:{port}'
    env=dict(os.environ,CUDY_MONITOR_BIND=f'127.0.0.1:{port}',CUDY_MONITOR_NATIVE_APK='1',
             CUDY_MONITOR_TELEMETRY_FIXTURE=str(root), CUDY_MONITOR_AUTH_FILE=str(root/'auth'),
             CUDY_MONITOR_SERVICE_DIR=str(root/'init'),CUDY_MONITOR_SERVICE_ACTIONS='0')
    (root/'init').mkdir()
    proc=subprocess.Popen([str(binary)],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    def get():
        with urllib.request.urlopen(url+'/api/status',timeout=5) as response:
            return json.load(response)
    def until(check, timeout=7):
        deadline=time.monotonic()+timeout
        last=None
        while time.monotonic()<deadline:
            try:
                last=get()
                if check(last): return last
            except OSError:
                pass
            time.sleep(.1)
        raise AssertionError(last)
    try:
        first=until(lambda d:d['telemetry']['cpu']=='warming')
        assert first['cpu'] is None and first['mem_used']==0 and first['mem_pct']==0
        assert first['connections']==0 and first['uptime']==0
        assert first['temps']==[] and first['cpu_temp'] is None and first['wifi_temp'] is None
        assert first['telemetry']['temperature']=='unavailable'
        write('/proc/stat','cpu 10 0 0 190 0 0 0 0\ncpu0 10 0 0 190 0 0 0 0\n')
        zero=until(lambda d:d['telemetry']['cpu']=='ok')
        assert zero['cpu']==0 and zero['cores'][0]['usage']==0
        assert zero['telemetry']['sample_sec']>=first['telemetry']['sample_sec']
        write('/proc/stat','cpu 0 BAD 0 90\n')
        write('/proc/meminfo','MemTotal: 1048576 kB\nMemAvailable: 2048576 kB\n')
        write('/sys/class/thermal/thermal_zone0/type','cpu')
        write('/sys/class/thermal/thermal_zone0/temp','BAD')
        broken=until(lambda d:d['telemetry']['cpu']=='invalid')
        assert broken['cpu'] is None and broken['mem_used'] is None and broken['mem_pct'] is None
        assert broken['telemetry']['memory']=='invalid' and broken['telemetry']['temperature']=='invalid'
        assert broken['cpu_temp'] is None
        write('/sys/class/thermal/thermal_zone0/temp','66000')
        write('/sys/class/thermal/thermal_zone1/type','wifi')
        write('/sys/class/thermal/thermal_zone1/temp','49000')
        valid=get()
        assert valid['cpu_temp']==66 and valid['wifi_temp']==49
        assert valid['telemetry']['temperature']=='ok'
        write('/sys/class/thermal/thermal_zone1/temp','0')
        partial=get()
        assert partial['cpu_temp']==66 and partial['wifi_temp'] is None and partial['telemetry']['temperature']=='partial'
        (root/'proc/meminfo').unlink()
        missing=get()
        assert missing['mem_total'] is None and missing['telemetry']['memory']=='unavailable'
        (root/'sys/class/thermal/thermal_zone0/temp').unlink()
        (root/'sys/class/thermal/thermal_zone0/type').unlink()
        (root/'sys/class/thermal/thermal_zone0').rmdir()
        (root/'sys/class/thermal/thermal_zone1/temp').unlink()
        (root/'sys/class/thermal/thermal_zone1/type').unlink()
        (root/'sys/class/thermal/thermal_zone1').rmdir()
        # Netis N6 issue #150: two equal hwmon readings are not evidence of aliasing.
        for index in (1, 0):
            write(f'/sys/class/hwmon/hwmon{index}/name', f'mt7915_phy{index}\n')
            write(f'/sys/class/hwmon/hwmon{index}/temp1_input', '47000\n')
            write(f'/sys/class/hwmon/hwmon{index}/temp1_label', 'temperature\n')
        sensors=until(lambda d:len(d['temps'])==2)
        assert [x['c'] for x in sensors['temps']]==[47.0,47.0]
        assert len({x['name'] for x in sensors['temps']})==2
        assert sensors['cpu_temp'] is None and sensors['wifi_temp']==47.0
        assert sensors['telemetry']['temperature']=='ok'
        alias=root/'sys/class/hwmon/hwmon1/temp1_input'
        alias.unlink()
        alias.symlink_to(root/'sys/class/hwmon/hwmon0/temp1_input')
        alias_sample=until(lambda d:len(d['temps'])==1)
        assert alias_sample['temps'][0]['c']==47.0
        alias.unlink()
        (root/'sys/class/hwmon/hwmon0/temp1_input').unlink()
        print('PASS status: warming/null, measured zero, invalid inputs, missing telemetry, CPU/Wi-Fi independent, Netis hwmon distinct and canonical alias')
    finally:
        proc.terminate()
        proc.wait(timeout=10)
