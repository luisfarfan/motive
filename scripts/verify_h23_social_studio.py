#!/usr/bin/env python3
"""H23 chat and alerts without Connect: guards, pacing, Live Deck and the panel.

Uses only `test_social_event` on this checkout's own debug instance, plus one
capture of that instance's own window per panel case. No synthetic input.
"""
import json, os, shutil, subprocess, time

from observe_h23_filters_ui import capture
from verify_h23_video_filters import DATA, ROOT, SOCKET

EXE = ROOT / 'target/h23/Contents/MacOS/motive'
OUT = DATA / f'evidence/h23-social-studio-{time.time_ns()}'
report = {'ok': False, 'checks': []}


def ctl(op, expect=True, **fields):
    done = subprocess.run([str(EXE), 'ctl', json.dumps({'op': op, **fields})], capture_output=True, text=True, timeout=30)
    value = json.loads(done.stdout)
    assert value['ok'] == expect, value
    return value


def code(op, **fields):
    return ctl(op, expect=False, **fields)['error']['code']


def alerts():
    return ctl('social')['social']['alerts']


def deck_state():
    return ctl('status')['state']['show_control']


def wait(what, test, timeout=20):
    end = time.monotonic() + timeout
    while not test(value := alerts()):
        assert time.monotonic() < end, (what, value)
        time.sleep(.05)
    return value


def check(name, fact):
    assert fact, name
    report['checks'].append(name)


class Owner:
    def __init__(self, name, **env):
        assert not SOCKET.exists(), SOCKET
        self.log = (OUT / f'{name}.log').open('w')
        self.app = subprocess.Popen([str(EXE)], cwd=ROOT, stdout=self.log, stderr=self.log,
                                    env={**os.environ, 'MOTIVE_CONNECT_SOCKET': '/private/tmp/motive-none.sock', **env})
        end = time.monotonic() + 30
        while subprocess.run([str(EXE), 'ctl', '{"op":"status"}'], capture_output=True).returncode:
            assert self.app.poll() is None and time.monotonic() < end, 'Motive did not start'
            time.sleep(.2)

    def stop(self):
        if self.app.poll() is None:
            self.app.terminate()      # Only the process started above.
            self.app.wait(timeout=20)
        SOCKET.unlink(missing_ok=True)
        self.log.close()


def rule_config(source):
    """A person's own deck and rule, which must survive ours."""
    return dict(config=dict(schema_version=1, variables={}, queue_capacity=8, rate_limit=10, rate_window_ms=1000,
                            max_actions_per_event=4, rules=[]),
                deck=dict(schema_version=1, id='mine', name='Mío', groups=[dict(id='g', label='G', order=0)],
                          buttons=[dict(id='b', group_id='g', label='Ocultar', icon='stop', order=0, enabled=True, shortcut=None,
                                        cooldown_ms=0, sensitive=False, target=dict(kind='overlay', source_ref=source, show=False))]))


def alert(kind, **changes):
    current = next(dict(k) for k in alerts()['kinds'] if k['kind'] == kind)
    current.pop('quantity')
    return ctl('configure_social_alert', **{**current, **changes})


def contracts():
    state = ctl('status')['state']
    scene = state['project']['graph']['active_scene']
    check('unknown scene is refused', code('add_chat_overlay', scene_id='scene-none', style='cards'))
    check('alerts need activation', code('test_social_event', event='follow') == 'ALERTS_INACTIVE')
    chat = ctl('add_chat_overlay', scene_id=scene, style='cards')['result']['source_id']
    source = ctl('add_alert_overlay', scene_id=scene)['result']['source_id']
    check('a chat is not an alert', code('activate_social_alerts', source_id=chat) == 'ALERT_SOURCE_INVALID')
    check('an alert is not a chat', code('set_chat_style', source_id=source, style='panel') == 'CHAT_SOURCE_INVALID')
    ctl('activate_social_alerts', source_id=source)
    check('own deck is created', deck_state()['deck']['id'] == 'social')

    ctl('update_overlay', source_id=source, definition=dict(kind='widget', widget=dict(
        kind='alert', title='Alerta', subtitle='', width=880, height=220, background=0x111e29, accent=0x33e8b5,
        color=0xf4f7fa, opacity=1.0, duration_ms=1000)))
    # The binding changed under a purely social session: no review is needed.
    revision = ctl('status')['state']['revision']
    for kind in ('gift', 'follow', 'bits'):
        ctl('test_social_event', event=kind)
    done = wait('three in a row', lambda a: a['raised'] == 3 and not a['on_screen'])
    check('three alerts, none failed', done['dropped'] == dict(queue_full=0, too_late=0, failed=0) and done['last_failure'] is None)
    report['revision_moves_for_three_alerts'] = ctl('status')['state']['revision'] - revision

    alert('bits', minimum=501)
    check('minimum filters a 500 Bits test', code('test_social_event', event='bits') == 'ALERT_KIND_DISABLED')
    alert('bits', minimum=500)
    ctl('test_social_event', event='bits')
    alert('follow', enabled=False)
    wait('change applied', lambda a: not a['changes_pending'])
    check('a disabled kind is refused', code('test_social_event', event='follow') == 'ALERT_KIND_DISABLED')
    alert('follow', enabled=True, cooldown_seconds=60)
    wait('pending rules applied', lambda a: not a['changes_pending'] and not a['on_screen'] and a['raised'] == 4)
    ctl('test_social_event', event='follow')
    wait('first follow', lambda a: a['raised'] == 5)
    before = alerts()['filtered']
    ctl('test_social_event', event='follow')            # Show Control decides when its turn comes.
    after = wait('cooldown', lambda a: a['filtered'] == before + 1)
    check('cooldown is a Show Control rule', after['raised'] == 5)
    check('templates are validated', code('configure_social_alert', kind='follow', enabled=True, minimum=0, cooldown_seconds=0,
                                         title='{token}', subtitle='', entrance='none') == 'INVALID_ALERT_TEMPLATE')
    wait('quiet', lambda a: not a['on_screen'] and not a['queued'])

    def style():
        return ctl('social')['social']['chat']['sources'][0]
    ctl('test_social_event', event='gift')
    wait('animating', lambda a: a['on_screen'])
    check('a style chosen during an animation waits', ctl('set_chat_style', source_id=chat, style='panel')['result'] == dict(pending=True)
          and style()['pending_style'] == 'panel' and style()['style'] == 'cards')
    end = time.monotonic() + 3
    while style()['pending_style']:
        assert time.monotonic() < end, style()
        time.sleep(.05)
    done = wait('gift with a style change', lambda a: a['raised'] == 6)
    check('it is applied and the alert is not disturbed', style()['style'] == 'panel' and done['last_failure'] is None)

    for _ in range(60):
        ctl('test_social_event', event='chat')
    shown = ctl('social')['social']['chat']['sources'][0]['on_screen']
    check('a burst keeps the newest, in order', shown == sorted(shown) and 0 < len(shown) <= 8)
    ctl('clear_social_chat')
    time.sleep(.3)
    check('chat clears', ctl('social')['social']['chat']['sources'][0]['on_screen'] == [])

    ctl('deactivate_social_alerts')
    check('deactivation closes our own session', deck_state().get('deck') is None)
    ctl('configure_show_control', **rule_config(source))
    ctl('activate_social_alerts', source_id=source)
    check("a person's deck is kept", deck_state()['deck']['id'] == 'mine')
    ctl('test_social_event', event='gift')
    wait('alert on their session', lambda a: a['on_screen'] or a['raised'] == 7)
    ctl('deactivate_social_alerts', expect=False)      # A job is running.
    wait('seventh', lambda a: a['raised'] == 7 and not a['on_screen'])
    ctl('deactivate_social_alerts')
    check('their deck stays after ours leaves', deck_state()['deck']['id'] == 'mine')

    lines = ''.join(json.dumps(m) + '\n' for m in (
        dict(jsonrpc='2.0', id=1, method='initialize', params=dict(protocolVersion='2025-06-18', capabilities={}, clientInfo=dict(name='t', version='1'))),
        dict(jsonrpc='2.0', method='notifications/initialized'),
        dict(jsonrpc='2.0', id=2, method='tools/call', params=dict(name='social', arguments={}))))
    reply = subprocess.run([str(EXE), 'mcp'], input=lines, capture_output=True, text=True, timeout=20).stdout
    check('MCP reads the same status', '"connection' in reply.replace('\\', '') and 'Mensaje de prueba' not in reply)
    ctl('save_project')


def remembered():
    """Three starts: active, still active, and forgotten once deactivated."""
    global owner
    ctl('load_project')
    source = alerts()['sources'][0]['source_id']
    ctl('activate_social_alerts', source_id=source)
    owner.stop()
    owner = Owner('second')
    before = alerts()
    check('before the project opens nothing is active', not before['active'] and before['resume_source_id'] == source)
    ctl('load_project')
    wait('active again', lambda a: a['active'] and a['source_id'] == source and a['resume_source_id'] is None, 5)
    raised = alerts()['raised']
    ctl('test_social_event', event='follow')
    wait('alert after a restart', lambda a: a['raised'] == raised + 1)
    check('alerts return and work after a restart', alerts()['last_failure'] is None)
    wait('idle', lambda a: not a['on_screen'])
    ctl('deactivate_social_alerts')
    owner.stop()
    owner = Owner('third')
    ctl('load_project')
    time.sleep(.5)
    check('a deactivation is remembered too', not alerts()['active'] and alerts()['resume_source_id'] is None)


owner = None
project = DATA / 'project.json'
saved = project.read_bytes() if project.exists() else None
try:
    assert not (DATA / 'social').exists(), "Move this checkout's var/social away first"
    OUT.mkdir(parents=True)
    shutil.copy2(ROOT / 'target/debug/motive', EXE)
    owner = Owner('contracts')
    contracts()
    owner.stop()
    owner = Owner('first')
    remembered()
    ctl('configure_social', connect=True, show_simulated=False, hide_commands=True)
    owner.stop()
    for name, view in (('panel', '1'), ('panel-bits', 'bits')):
        owner = Owner(name, MOTIVE_UI_SOCIAL=view)
        if name == 'panel-bits':                         # The saved project, with alerts active.
            ctl('load_project')
            ctl('activate_social_alerts', source_id=alerts()['sources'][0]['source_id'])
        time.sleep(1.5)
        capture(owner.app.pid, OUT / f'{name}.png')
        owner.stop()
    report['ok'] = True
finally:
    if owner:
        owner.stop()
        shutil.rmtree(DATA / 'social', ignore_errors=True)   # Checked absent at the start.
        if saved is None:
            project.unlink(missing_ok=True)      # Written by this run.
        else:
            project.write_bytes(saved)
    if OUT.is_dir():
        (OUT / 'report.json').write_text(json.dumps(report, indent=1, ensure_ascii=False))
        print('ok' if report['ok'] else 'FAILED', OUT, *report['checks'], sep='\n')
