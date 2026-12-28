#!/usr/bin/env python3
"""H23: exercise the connector commands on a real, owned Motive instance.

Launches this checkout's debug build (data and socket under var/), talks to it
through `motive ctl` and the stdio MCP adapter, and runs the Twitch device code
flow against a loopback stand-in written from Twitch's official documentation.

It never contacts a platform, never opens a browser, never reads or writes a
Keychain item itself and stops only the process it started, by pid. The private
connector files that existed before the run are restored afterwards.
"""
import http.server
import json
import os
import pathlib
import shutil
import stat
import subprocess
import threading
import time
import urllib.parse

ROOT = pathlib.Path(__file__).resolve().parents[1]
EXE = ROOT / 'target/debug/motive'
DATA = ROOT / 'var'
SOCKET = DATA / 'run/motive.sock'
STORE = DATA / 'connectors'
OUT = DATA / 'evidence/h23'
CLIENT = 'h23standinclient0000000000000001'
ACCESS = 'h23-standin-access-token-0123456789abcdef'
REFRESH = 'h23-standin-refresh-token-0123456789abcdef'
DEVICE = 'h23-standin-device-code-0123456789abcdef'
USER_CODE = 'H23X-TEST'
TOOLS = {'connectors', 'configure_connector', 'connect_account', 'cancel_connector_job',
         'refresh_connector', 'sync_connector_destination', 'prepare_connector_broadcast',
         'disconnect_account'}


def ctl(op, **args):
    done = subprocess.run([str(EXE), 'ctl', json.dumps({'op': op, **args})],
                          capture_output=True, text=True, timeout=20)
    return json.loads(done.stdout)


def refused(reply, code):
    assert reply['ok'] is False and reply['error']['code'] == code, reply
    assert reply['error']['message'] and reply['error']['message'] != code, reply


def platform(name):
    return next(p for p in ctl('connectors')['connectors']['platforms'] if p['platform'] == name)


class Owner:
    def __init__(self, name):
        assert not SOCKET.exists(), 'An owner already uses this checkout; close it first'
        self.log = (OUT / f'{name}-owner.log').open('w')
        self.process = subprocess.Popen([str(EXE)], cwd=ROOT, stdout=self.log, stderr=self.log)
        deadline = time.monotonic() + 30
        while True:
            assert self.process.poll() is None, 'Owner exited at startup'
            assert time.monotonic() < deadline, 'Owner startup timeout'
            if SOCKET.exists():
                try:
                    if ctl('status')['state']['pid'] == self.process.pid:
                        return
                except (ValueError, KeyError, subprocess.TimeoutExpired):
                    pass
            time.sleep(.2)

    def close(self):
        if self.process.poll() is None:
            try:
                ctl('shutdown')
                self.process.wait(timeout=20)
            except (subprocess.TimeoutExpired, ValueError, KeyError):
                self.process.terminate()  # our own pid only
                self.process.wait(timeout=10)
        self.log.close()
        return self.process.returncode


class Twitch(http.server.BaseHTTPRequestHandler):
    """Device code grant, validation and Get Users as Twitch documents them."""
    requests = []
    approved = False

    def log_message(self, *_):
        pass

    def reply(self, status, body):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def record(self, form):
        Twitch.requests.append({'method': self.command, 'path': self.path,
                                'authorization': self.headers.get('Authorization'),
                                'client_id_header': self.headers.get('Client-Id'),
                                'cookie': self.headers.get('Cookie'), 'form': form})

    def do_POST(self):
        size = int(self.headers.get('Content-Length', '0'))
        form = dict(urllib.parse.parse_qsl(self.rfile.read(size).decode()))
        self.record(form)
        if self.path == '/oauth2/device':
            if form.get('client_id') != CLIENT or form.get('scopes') != 'channel:read:stream_key':
                return self.reply(400, {'status': 400, 'message': 'invalid client'})
            port = self.server.server_address[1]
            return self.reply(200, {'device_code': DEVICE, 'expires_in': 1800, 'interval': 1,
                                    'user_code': USER_CODE,
                                    'verification_uri': f'http://127.0.0.1:{port}/activate?device-code={USER_CODE}'})
        if self.path == '/oauth2/token':
            if (form.get('client_id') != CLIENT or form.get('device_code') != DEVICE
                    or form.get('grant_type') != 'urn:ietf:params:oauth:grant-type:device_code'):
                return self.reply(400, {'status': 400, 'message': 'invalid device code'})
            if not Twitch.approved:
                return self.reply(400, {'status': 400, 'message': 'authorization_pending'})
            return self.reply(200, {'access_token': ACCESS, 'expires_in': 14400,
                                    'refresh_token': REFRESH,
                                    'scope': ['channel:read:stream_key'], 'token_type': 'bearer'})
        if self.path == '/oauth2/revoke':
            return self.reply(200, {})
        self.reply(404, {'status': 404, 'message': 'not found'})

    def do_GET(self):
        self.record(None)
        if self.path == '/oauth2/validate' and self.headers.get('Authorization') == f'OAuth {ACCESS}':
            return self.reply(200, {'client_id': CLIENT, 'login': 'h23creator', 'user_id': '230023',
                                    'scopes': ['channel:read:stream_key'], 'expires_in': 14000})
        if (self.path == '/helix/users' and self.headers.get('Authorization') == f'Bearer {ACCESS}'
                and self.headers.get('Client-Id') == CLIENT):
            return self.reply(200, {'data': [{'id': '230023', 'login': 'h23creator',
                                              'display_name': 'H23 Creator'}]})
        self.reply(401, {'status': 401, 'message': 'invalid access token'})


def private(path, mode):
    assert stat.S_IMODE(path.stat().st_mode) == mode, (path, oct(path.stat().st_mode))


def no_secret(text, where):
    for secret in (ACCESS, REFRESH, DEVICE):
        assert secret not in text, f'secret reached {where}'


def commands(report):
    status = ctl('connectors')
    assert status['ok'] and status['pid'], status
    view = status['connectors']
    assert [p['platform'] for p in view['platforms']] == ['twitch', 'youtube', 'kick', 'tiktok']
    assert view['secrets_exposed'] is False and view['automatic_start'] is False
    assert all(p['account'] is None and p['job'] is None for p in view['platforms'])
    assert platform('twitch')['missing'] == ['client_id']
    assert platform('kick')['missing'] == ['client_id', 'client_secret']
    assert platform('tiktok')['official_api'] is False and platform('tiktok')['missing'] == []
    refused(ctl('connect_account', platform='twitch'), 'CLIENT_ID_MISSING')
    refused(ctl('connect_account', platform='tiktok'), 'PLATFORM_MANUAL_ONLY')
    refused(ctl('configure_connector', platform='tiktok', client_id='abc'), 'PLATFORM_MANUAL_ONLY')
    refused(ctl('configure_connector', platform='twitch', client_id='has space'), 'INVALID_CLIENT_ID')
    refused(ctl('sync_connector_destination', platform='twitch'), 'ACCOUNT_NOT_CONNECTED')
    refused(ctl('refresh_connector', platform='youtube'), 'ACCOUNT_NOT_CONNECTED')
    refused(ctl('disconnect_account', platform='kick'), 'ACCOUNT_NOT_CONNECTED')
    refused(ctl('cancel_connector_job', platform='twitch'), 'CONNECTOR_IDLE')
    # No command shape can carry a secret or a server address.
    for extra in ({'client_secret': 'x'}, {'endpoints': {}}, {'redirect_port': 5000}, {'token': 'x'}):
        reply = ctl('configure_connector', platform='kick', client_id='KICKAPP01', **extra)
        assert reply['ok'] is False, reply
    assert platform('kick')['client_id'] is None
    assert ctl('configure_connector', platform='kick', client_id='KICKAPP01')['ok']
    refused(ctl('connect_account', platform='kick'), 'CLIENT_SECRET_REQUIRED')
    assert platform('kick')['missing'] == ['client_secret']
    assert platform('kick')['redirect_uri'] == 'http://localhost:47821/callback'
    assert ctl('configure_connector', platform='kick', client_id=None)['ok']
    assert ctl('configure_connector', platform='twitch', client_id=CLIENT)['ok']
    private(STORE, 0o700)
    private(STORE / 'config.json', 0o600)
    saved = json.loads((STORE / 'config.json').read_text())
    assert saved == {'version': 1, 'platforms': {'kick': {}, 'twitch': {'client_id': CLIENT}}} \
        or saved == {'version': 1, 'platforms': {'twitch': {'client_id': CLIENT}}}, saved
    assert ctl('destinations')['destinations']['destinations'] == []
    report['commands'] = 'PASS'


def mcp(report):
    adapter = subprocess.Popen([str(EXE), 'mcp'], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    count = 0

    def rpc(method, params=None):
        nonlocal count
        count += 1
        adapter.stdin.write(json.dumps({'jsonrpc': '2.0', 'id': count, 'method': method,
                                        'params': params or {}}) + '\n')
        adapter.stdin.flush()
        return json.loads(adapter.stdout.readline())

    try:
        rpc('initialize', {'protocolVersion': '2025-06-18', 'capabilities': {},
                           'clientInfo': {'name': 'motive-h23', 'version': '1'}})
        adapter.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n')
        adapter.stdin.flush()
        listed = {tool['name']: tool for tool in rpc('tools/list')['result']['tools']}
        assert TOOLS <= set(listed), TOOLS - set(listed)
        for name in TOOLS:
            properties = listed[name]['inputSchema'].get('properties', {})
            assert not {'client_secret', 'token', 'stream_key', 'endpoints'} & set(properties), name
        called = rpc('tools/call', {'name': 'connectors', 'arguments': {}})
        assert not called['result'].get('isError'), called
        text = called['result']['content'][0]['text']
        assert json.loads(text)['connectors']['secrets_exposed'] is False
        bad = rpc('tools/call', {'name': 'connect_account', 'arguments': {'platform': 'tiktok'}})
        assert bad['result']['isError'], bad
        smuggled = rpc('tools/call', {'name': 'configure_connector',
                                      'arguments': {'platform': 'twitch', 'client_id': CLIENT,
                                                    'client_secret': 'x'}})
        assert smuggled['result']['isError'], smuggled
    finally:
        adapter.stdin.close()
        adapter.wait(timeout=5)
    report['mcp'] = 'PASS'


def device_flow(report, port):
    row = platform('twitch')
    assert row['test_endpoints'] is True and row['client_id'] == CLIENT, row
    assert ctl('connect_account', platform='twitch')['ok']
    refused(ctl('connect_account', platform='twitch'), 'CONNECTOR_BUSY')
    deadline = time.monotonic() + 20
    while True:
        job = platform('twitch')['job']
        if job and job['phase'] == 'awaiting_user':
            break
        assert time.monotonic() < deadline, platform('twitch')
        time.sleep(.3)
    assert job['kind'] == 'connect' and job['authorization']['user_code'] == USER_CODE, job
    assert job['authorization']['browser_url'].startswith(f'http://127.0.0.1:{port}/activate'), job
    no_secret(json.dumps(ctl('connectors')), 'the connectors status while waiting')
    time.sleep(2.5)  # at least one documented authorization_pending poll
    Twitch.approved = True  # the stand-in owner "enters the code"
    deadline = time.monotonic() + 30
    while platform('twitch')['job'] is not None:
        assert time.monotonic() < deadline, platform('twitch')
        time.sleep(.3)
    final = platform('twitch')
    last = final['last']
    paths = [r['path'] for r in Twitch.requests]
    assert paths[0] == '/oauth2/device' and '/oauth2/validate' in paths, paths
    pending = [r for r in Twitch.requests if r['path'] == '/oauth2/token']
    assert len(pending) >= 2, 'expected authorization_pending polls before the grant'
    assert all(r['cookie'] is None for r in Twitch.requests)
    assert all('client_secret' not in (r['form'] or {}) for r in Twitch.requests)
    if last['ok']:
        # A team-signed build: the token is in the Keychain and only metadata is visible.
        assert final['account']['login'] == 'h23creator', final
        assert final['account']['display_name'] == 'H23 Creator', final
        report['keychain'] = 'signed identity: account connected, then disconnected'
        assert ctl('disconnect_account', platform='twitch')['ok']
        deadline = time.monotonic() + 30
        while platform('twitch')['job'] is not None or platform('twitch')['account'] is not None:
            assert time.monotonic() < deadline, platform('twitch')
            time.sleep(.3)
        assert '/oauth2/revoke' in [r['path'] for r in Twitch.requests]
    else:
        # This Mac has no team signing identity: the Keychain refuses and nothing is kept.
        assert last['error']['code'] == 'CREDENTIAL_SIGNED_IDENTITY_REQUIRED', last
        assert final['account'] is None, final
        accounts = STORE / 'accounts.json'
        assert not accounts.exists() or json.loads(accounts.read_text())['accounts'] == []
        # The grant Motive could not keep was handed back to the platform.
        revoked = [r for r in Twitch.requests if r['path'] == '/oauth2/revoke']
        assert len(revoked) == 1 and revoked[0]['form'] == {'client_id': CLIENT, 'token': ACCESS}, revoked
        report['keychain'] = ('no signed identity: token storage refused, grant revoked, '
                              'no account kept (fail closed)')
    assert ctl('destinations')['destinations']['destinations'] == []
    no_secret(json.dumps(ctl('connectors')), 'the connectors status')
    no_secret(json.dumps(ctl('status')), 'the studio status')
    for file in STORE.glob('*'):
        no_secret(file.read_text(), str(file))
    report['device_flow'] = {'result': 'PASS', 'last': last,
                             'requests': [{'method': r['method'], 'path': r['path']} for r in Twitch.requests]}


def main():
    assert EXE.is_file(), 'Build first: cargo build --locked'
    OUT.mkdir(parents=True, exist_ok=True)
    backup = OUT / 'connectors-before-run'
    assert not backup.exists(), f'A previous run left {backup}; restore it first'
    if STORE.exists():
        shutil.move(STORE, backup)
    report = {'ok': False, 'executable': str(EXE), 'socket': str(SOCKET)}
    owner = server = None
    try:
        owner = Owner('commands')
        report['owner_pids'] = [owner.process.pid]
        commands(report)
        mcp(report)
        report['first_exit'] = owner.close()
        owner = None
        server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Twitch)
        port = server.server_address[1]
        threading.Thread(target=server.serve_forever, daemon=True).start()
        base = f'http://127.0.0.1:{port}'
        config = STORE / 'config.json'
        config.write_text(json.dumps({'version': 1, 'platforms': {'twitch': {
            'client_id': CLIENT,
            'endpoints': {'auth': base, 'token': base, 'api': base, 'ingest': base}}}}))
        os.chmod(config, 0o600)
        owner = Owner('device-flow')
        report['owner_pids'].append(owner.process.pid)
        device_flow(report, port)
        report['second_exit'] = owner.close()
        owner = None
        for name in ('commands-owner.log', 'device-flow-owner.log'):
            no_secret((OUT / name).read_text(errors='replace'), name)
        report['ok'] = True
    finally:
        if owner:
            owner.close()
        if server:
            server.shutdown()
        shutil.rmtree(STORE, ignore_errors=True)
        if backup.exists():
            shutil.move(backup, STORE)
        (OUT / 'connectors-app.json').write_text(json.dumps(report, indent=2))
    print(json.dumps({k: report[k] for k in ('commands', 'mcp', 'keychain') if k in report}, indent=2))
    print('H23 connector commands, MCP tools and the device code flow verified on the owned instance.')


if __name__ == '__main__':
    main()
