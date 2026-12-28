#!/usr/bin/env python3
"""H23 chat and alerts: a real MOTIVE Connect daemon, its simulator and a recording.

Starts this checkout's debug build and a private Connect daemon, both with their
own data, and stops only those two processes. Every event comes from Connect's
simulator: no account, no platform and no network. Approving the route is a
person's step in real use; here the script does it on its own throwaway daemon.

    python3 scripts/verify_h23_social.py --connect <path to motive-connect>
"""
import argparse, json, os, pathlib, shutil, subprocess, tempfile, time

ROOT = pathlib.Path(__file__).resolve().parents[1]
DATA = ROOT / 'var'
SOCKET = DATA / 'run/motive.sock'
CONTENTS = ROOT / 'target/h23/Contents'   # Same layout as scripts/bundle.py.
EXE = CONTENTS / 'MacOS/motive'
OUT = DATA / f'evidence/h23-social-{time.time_ns()}'
KINDS = ['chat.message', 'follow', 'subscription', 'subscription.gift', 'bits', 'gift.virtual']
LINES = [('Ana', 'twitch', '¡Hola a todos! Qué bien se ve hoy 👋'), ('Leo', 'youtube', 'Primera vez por aquí'),
         ('Marta', 'kick', 'jajaja 😂😂'), ('Sofía', 'tiktok', '<b>esto</b> no es {viewer} ni negrita, solo texto'),
         ('Ana', 'twitch', '!orden que no debe verse'),
         ('Iván', 'twitch', 'Un mensaje bastante más largo para comprobar que ocupa varias líneas y que las tarjetas anteriores suben sin saltos'),
         ('ليلى', 'youtube', 'مرحبا بالجميع'), ('健太', 'twitch', 'こんにちは！'), ('Leo', 'youtube', '¿Qué juego toca después?'),
         ('Marta', 'kick', 'Vamos equipo 🎉'), ('Noa', 'tiktok', 'Saludos desde Lima')]

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--connect', required=True, type=pathlib.Path)
args = parser.parse_args()
report = {'ok': False, 'timeline': []}
app = daemon = None


def run(*command, **kw):
    done = subprocess.run([str(x) for x in command], capture_output=True, text=True, **kw)
    assert done.returncode == 0, (command, done.stdout, done.stderr)
    return done.stdout


def ctl(op, expect=True, **fields):
    done = subprocess.run([str(EXE), 'ctl', json.dumps({'op': op, **fields})], capture_output=True, text=True, timeout=30)
    value = json.loads(done.stdout)
    assert value['ok'] == expect, value
    return value


def social():
    return ctl('social')['social']


def wait(what, read, test, timeout=20):
    end = time.monotonic() + timeout
    while True:
        value = read()
        if test(value):
            return value
        assert time.monotonic() < end, (what, value)
        time.sleep(.1)


def phase(name, timeout=20):
    return wait(name, lambda: social()['connection'], lambda c: c['phase'] == name, timeout)


work = pathlib.Path(tempfile.mkdtemp(prefix='mc-', dir='/private/tmp'))   # A socket path is limited to 103 bytes.
os.chmod(work, 0o700)
env = {**os.environ, 'MOTIVE_CONNECT_DATA': str(work / 'd'), 'MOTIVE_CONNECT_SOCKET': str(work / 's' / 'c.sock')}
(work / 's').mkdir(mode=0o700)


def connect(*command):
    return run(args.connect, *command, env=env)


def start_daemon():
    global daemon
    with (OUT / 'connect.log').open('a') as log:
        daemon = subprocess.Popen([str(args.connect), 'daemon'], env=env, stdout=log, stderr=log)
    wait('daemon', lambda: subprocess.run([str(args.connect), 'status'], env=env, capture_output=True).returncode, lambda c: c == 0)


def stop_daemon():
    daemon.terminate()          # Only the daemon started above.
    daemon.wait(timeout=10)


def chat(viewer, provider, text):
    connect('simulate', 'chat', text, '--viewer', viewer, '--provider', provider)
    for _ in range(3):
        shown = social()['chat']['sources'][0]['on_screen'] if social()['chat']['sources'] else []
        assert shown == sorted(set(shown)), ('order', shown)
        if shown:
            assert shown[0] >= report.get('oldest', 0), ('an old message came back', shown, report['oldest'])
            report['oldest'] = shown[0]


def follow(viewer, provider):
    connect('simulate', 'event', json.dumps({'payload': {'kind': 'follow'}, 'viewer': {'id': 'v1', 'display_name': viewer}, 'provider': provider}))


def record(name, actions):
    started = ctl('start_recording')['state']
    wait('recording', lambda: ctl('status')['state']['output'], lambda o: o == 'recording')
    origin = time.monotonic()

    def mark(text):
        report['timeline'].append([name, round(time.monotonic() - origin, 2), text])
    actions(mark)
    ctl('stop_output')
    wait('idle', lambda: ctl('status')['state']['output'], lambda o: o == 'idle', 40)
    path = ROOT / started['output_path']
    report[name] = str(path)
    folder = OUT / name
    folder.mkdir()
    run('ffmpeg', '-nostdin', '-v', 'error', '-i', path, '-vf', 'fps=2', folder / '%03d.png')
    run('ffmpeg', '-nostdin', '-v', 'error', '-i', path, '-vf', 'fps=1,scale=480:-2,tile=5x4', '-frames:v', '1', OUT / f'{name}-sheet.png')
    print('recorded', name, len(list(folder.iterdir())), 'frames', flush=True)


def alerts_done(raised):
    return wait(f'{raised} alerts', lambda: social()['alerts'],
                lambda a: a['raised'] == raised and not a['queued'] and not a['on_screen'], 40)


try:
    assert not SOCKET.exists(), f'Another instance or a stale socket owns {SOCKET}'
    assert not (DATA / 'social').exists(), 'Move this checkout\'s var/social away first'
    OUT.mkdir(parents=True)
    EXE.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(ROOT / 'target/debug/motive', EXE)
    shutil.copy2(ROOT / '.deps/OBS.app/Contents/MacOS/obs-ffmpeg-mux', EXE.parent / 'obs-ffmpeg-mux')
    if not (CONTENTS / 'Frameworks').exists():
        (CONTENTS / 'Frameworks').symlink_to(ROOT / '.deps/OBS.app/Contents/Frameworks')
    with (OUT / 'app.log').open('w') as log:
        app = subprocess.Popen([str(EXE)], cwd=ROOT, env=env, stdout=log, stderr=log)
    wait('app', lambda: subprocess.run([str(EXE), 'ctl', '{"op":"status"}'], capture_output=True).returncode, lambda c: c == 0, 30)
    scene = ctl('status')['state']['project']['graph']['active_scene']

    # Without Connect nothing changes; the panel's states are told apart.
    first = social()
    assert first['connection']['phase'] == 'off' and not (DATA / 'social').exists(), first
    ctl('configure_social', connect=True, show_simulated=False, hide_commands=True)
    token = pathlib.Path(phase('unregistered')['token_file'])
    start_daemon()
    connect('consumers', 'add', 'motive', '--name', 'MOTIVE', '--token-file', token)
    phase('connected')
    stop_daemon()
    phase('daemon_absent')
    start_daemon()
    assert phase('connected')['connections'] == 2

    # Sources, rules and their guards.
    chat_id = ctl('add_chat_overlay', scene_id=scene, style='cards')['result']['source_id']
    ctl('test_social_event', expect=False, event='follow')
    alert_id = ctl('add_alert_overlay', scene_id=scene)['result']['source_id']
    ctl('activate_social_alerts', expect=False, source_id=chat_id)
    ctl('activate_social_alerts', source_id=alert_id)
    ctl('configure_social_alert', kind='gift', enabled=True, minimum=0, cooldown_seconds=0,
        title='{viewer} envió {item} × {count}', subtitle='Gracias desde {provider}', entrance='slide')

    # A route that nobody approved delivers nothing; simulated events need the switch.
    proposal = json.loads(connect('routes', 'prepare', 'motive', *[x for k in KINDS for x in ('--kind', k)]))
    route = proposal.get('route_id') or proposal.get('id') or proposal['route']['route_id']
    chat('Nadie', 'twitch', 'sin ruta')
    time.sleep(1.5)
    assert social()['connection']['received'] == 0
    connect('routes', 'approve', route, '--yes')
    chat('Nadie', 'twitch', 'simulado oculto')
    wait('ignored', social, lambda s: s['events']['simulated_ignored'] >= 1)
    assert social()['events']['chat'] == 0
    ctl('configure_social', connect=True, show_simulated=True, hide_commands=True)

    def horizontal(mark):
        time.sleep(1)
        for viewer, provider, text in LINES[:7]:
            chat(viewer, provider, text)
            mark(f'chat {viewer}')
            time.sleep(.6)
        # Sent together: they must appear one after the other, gift first.
        connect('simulate', 'gift', 'Rosa', '--count', '5', '--viewer', 'Leo', '--provider', 'tiktok')
        follow('Marta', 'twitch')
        mark('gift Leo and follow Marta sent')
        seen = wait('queue', lambda: social()['alerts'], lambda a: a['on_screen'] and a['queued'] == 1)
        report['queued_behind_gift'] = {k: seen[k] for k in ('raised', 'queued', 'on_screen')}
        for viewer, provider, text in LINES[7:]:
            chat(viewer, provider, text)
            mark(f'chat {viewer}')
            time.sleep(.6)
        stop_daemon()
        mark('Connect stopped')
        start_daemon()
        phase('connected')
        mark('Connect back')
        chat('Ana', 'twitch', 'Seguimos después de reconectar')
        alerts_done(2)
        mark('both alerts done')
        time.sleep(1)
    record('horizontal', horizontal)
    status = social()
    assert status['events']['hidden_commands'] == 1 and status['alerts']['last_failure'] is None, status
    assert status['connection']['connections'] == 3 and status['events']['chat'] == 11, status

    report['oldest'] = 0                   # A new style lays the list out again.
    ctl('set_variant', variant='vertical')
    ctl('set_chat_style', source_id=chat_id, style='panel')

    def vertical(mark):
        time.sleep(1.5)
        chat('Noa', 'tiktok', 'Ahora en vertical 📱')
        connect('simulate', 'event', json.dumps({'payload': {'kind': 'bits', 'bits': 500, 'message': '¡Vamos!'},
                                                 'viewer': {'id': 'v2', 'display_name': 'Iván'}, 'provider': 'twitch'}))
        alerts_done(3)
        report['oldest'] = 0
        ctl('set_chat_style', source_id=chat_id, style='minimal')
        mark('minimal')
        time.sleep(1)
        chat('Ana', 'twitch', 'Y sin fondo también se lee')
        time.sleep(2)
    record('vertical', vertical)
    report['final'] = social()
    text = json.dumps(ctl('status'))
    secret = token.read_text().strip()
    assert secret not in text and secret not in (OUT / 'app.log').read_text() and 'Seguimos después' not in text
    ctl('request_shutdown')
    app.wait(timeout=20)
    report['ok'] = True
finally:
    for process in (app, daemon):          # Only the processes started above.
        if process and process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=15)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
    if app:
        SOCKET.unlink(missing_ok=True)     # Created by that same process.
        shutil.rmtree(DATA / 'social', ignore_errors=True)   # Checked absent at the start.
    shutil.rmtree(work, ignore_errors=True)
    if OUT.is_dir():
        (OUT / 'report.json').write_text(json.dumps(report, indent=1, ensure_ascii=False))
        print('ok' if report['ok'] else 'FAILED', OUT / 'report.json')
