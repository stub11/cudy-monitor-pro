#!/usr/bin/env python3
"""Read-only local HTTP regression using a synthetic OpenWrt init directory."""
import json
import os
import pathlib
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request

binary = pathlib.Path(sys.argv[1] if len(sys.argv)>1 else 'cudy-monitor/target/debug/cudy-monitor-pro').resolve()
with tempfile.TemporaryDirectory(prefix='monitor-discovery-') as tmp:
    init = pathlib.Path(tmp) / 'init'
    init.mkdir()
    d2k = init / 'd2k'
    mystery = init / 'mystery'
    for path in (d2k, mystery):
        path.write_text('#!/bin/sh /etc/rc.common\nSTART=99\n')
        path.chmod(0o755)
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    url = f'http://127.0.0.1:{port}'
    env = dict(os.environ, CUDY_MONITOR_BIND=f'127.0.0.1:{port}', CUDY_MONITOR_NATIVE_APK='1',
               CUDY_MONITOR_SERVICE_DIR=str(init), CUDY_MONITOR_SERVICE_ACTIONS='1', CUDY_MONITOR_AUTH_FILE=str(pathlib.Path(tmp)/'auth'))
    proc = subprocess.Popen([str(binary)], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    def get(path):
        with urllib.request.urlopen(url+path, timeout=5) as response:
            return json.load(response)
    def snapshot(expected, scan='complete'):
        status, listing = get('/api/status'), get('/api/services')
        assert status['services_scan_status']==listing['scan_status']==scan, (status,listing)
        assert status['services_manager']==listing['manager']=='openwrt'
        def states(rows):
            return {r['id']: (r['state'], r['installed']) for r in rows}
        assert states(status['services'])==states(listing['services'])==expected, (status['services'],listing['services'])
        assert not status['service_actions_enabled'] and not listing['service_actions_enabled']
    try:
        for i in range(30):
            try:
                get('/api/status')
                break
            except OSError:
                time.sleep(.1)
        # mystery has no process adapter; D2K is installed and not running in this fixture.
        snapshot({'d2k': ('stopped', True), 'mystery': ('unknown', True)})
        d2k.unlink()
        snapshot({'mystery': ('unknown', True)})
        mystery.unlink()
        snapshot({})
        init.rmdir()
        snapshot({}, 'unavailable')
        # Authorized operator + explicit service opt-in still cannot mutate DNS.
        init.mkdir()
        for filename in ('doqd','doq-web'):
            unit=init/filename
            unit.write_text('#!/bin/sh /etc/rc.common\nSTART=99\nPROCS='+filename+'\nexit 99\n')
            unit.chmod(0o755)
        key=subprocess.check_output([str(binary),'--enable-auth'],env=env,text=True).strip()
        with urllib.request.urlopen(urllib.request.Request(url+'/api/status',headers={'X-Monitor-Token':key}),timeout=5) as response:
            authorized=json.load(response)
        assert authorized['auth_enabled'] and authorized['service_actions_enabled'] and not authorized['update_actions_enabled']
        assert {r['id'] for r in authorized['services'] if r['protected']}=={'doqd','doq-web'}
        for name in ('doq','doqd','doq-web'):
            for verb in ('start','stop','restart','enable','disable'):
                request=urllib.request.Request(url+'/api/service/'+name+'/'+verb,method='POST',headers={
                    'Origin':url,'X-Monitor-Action':verb,'X-Monitor-Token':key})
                try:
                    urllib.request.urlopen(request,timeout=5)
                    raise AssertionError('protected action allowed: '+name+'/'+verb)
                except urllib.error.HTTPError as error:
                    assert error.code==403, (name,verb,error.code)
        # Exact visible affected IDs must survive the UI-confirmation ->
        # backend discovery window, even in the supported token path. No
        # fixture service script should ever execute for these rejected POSTs.
        marker=pathlib.Path(tmp)/'unexpected-action'
        def fixture_unit(name):
            unit=init/name
            unit.write_text('#!/bin/sh /etc/rc.common\nPROCS='+name+'\nprintf executed > '+str(marker)+'\n')
            unit.chmod(0o755)
            return unit
        fixture_unit('d2k');old=fixture_unit('sample')
        with urllib.request.urlopen(urllib.request.Request(url+'/api/services',headers={'X-Monitor-Token':key}),timeout=5) as response:
            shown=json.load(response)
        assert {r['id'] for r in shown['services'] if r['state']=='stopped' and not r['protected']}=={'d2k','sample'}
        old.unlink();fixture_unit('replacement')
        for query,want in [('confirm=2',400),('confirm=2&ids=d2k,sample',409),('confirm=2&ids=sample,d2k',400),('confirm=2&ids=d2k,d2k',400)]:
            request=urllib.request.Request(url+'/api/services/bulk/start?'+query,method='POST',headers={
                'Origin':url,'X-Monitor-Action':'bulk-start','X-Monitor-Token':key})
            try:
                urllib.request.urlopen(request,timeout=5)
                raise AssertionError('unsafe bulk confirmation accepted')
            except urllib.error.HTTPError as error:
                assert error.code==want,(query,error.code,want)
        assert not marker.exists(),'rejected request ran a fixture service'
        print('PASS exact visible bulk ID list: same-count replacement, count-only, unsorted and duplicate all denied')
        print('PASS protected DoQ and aliases: all 15 authenticated mutation attempts denied')
        print('PASS /api/status and /api/services: discovery, absence, stopped, unknown, removal, empty, unavailable')
    finally:
        proc.terminate()
        proc.wait(timeout=10)
