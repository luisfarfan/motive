#!/usr/bin/env python3
"""H23 evidence: Motive starts again after any death, and only once at a time.

Starts this checkout's own target/Motive.app and signals only the processes it
started, by pid. It records the built-in pattern and tone. Results stay in
var/evidence/h23 (ignored by git). Usage: verify_h23_clean_start.py [GROUP...]
Groups: kill term second race signals cycles
"""
import json
import os
import pathlib
import random
import signal
import subprocess
import sys
import tempfile
import time

from h7_support import Client, ROOT, profile
from verify_h23_formats import APP, DATA, OUT, decode

SOCKET = DATA / 'run/motive.sock'
RECORDINGS = DATA / 'recordings'
CYCLES = 20
LAUNCHED = []


def ctl(op='status', **args):
    answer = subprocess.run([str(APP), 'ctl', json.dumps({'op': op, **args})], capture_output=True, text=True)
    return json.loads(answer.stdout)


def launch():
    """A plain launch: nothing is cleaned up first. A shell's '&' would make this
    script, and so Motive, ignore SIGINT; Motive respects that, so undo it."""
    log = tempfile.TemporaryFile('w+')
    process = subprocess.Popen([str(APP)], stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True,
                               preexec_fn=lambda: signal.signal(signal.SIGINT, signal.SIG_DFL))
    process.log = log
    LAUNCHED.append(process)
    return process


def events(process):
    process.log.seek(0)
    found = []
    for line in process.log:
        try:
            value = json.loads(line)
            found.append(value.get('event') or value['error']['code'])
        except (ValueError, KeyError, TypeError, AttributeError):
            pass
    return found


def ready(process, timeout=60):
    begin = time.monotonic()
    while time.monotonic() - begin < timeout:
        assert process.poll() is None, ('Motive exited while starting', process.returncode, events(process))
        answer = ctl()
        if answer['ok']:
            assert answer['state']['pid'] == process.pid, 'Another Motive answered'
            return round(time.monotonic() - begin, 2)
        time.sleep(.1)
    raise AssertionError(answer)


def start():
    process = launch()
    return process, ready(process)


def record(container='mkv', seconds=4):
    client = Client()
    client.call('select_audio', id='tone')
    client.wait(lambda s: not s['issues'], 20)
    client.call('upsert_output_profile', profile={**profile('h23-clean'), 'video_codec': 'h264', 'container': container})
    client.call('select_output_profile', target='recording', profile_id='h23-clean')
    client.call('start_output', target='recording')
    state = client.wait(lambda s: s['outputs']['recording']['phase'] == 'active', 15)
    client.close()
    time.sleep(seconds)
    return pathlib.Path(state['outputs']['recording']['path'])


def die(process, sig=signal.SIGKILL, group=False):
    begin = time.monotonic()
    (os.killpg if group else os.kill)(process.pid, sig)
    process.wait(timeout=30)
    return {'exit': process.returncode, 'seconds': round(time.monotonic() - begin, 2), 'socket_left': SOCKET.exists()}


def group_kill():
    """SIGKILL, then start with no manual step. Planted leftovers disappear."""
    process, first = start()
    death = die(process)
    assert death['exit'] == -signal.SIGKILL and death['socket_left'], death
    refused = ctl()
    planted = [RECORDINGS / '.motive-1.partial.mp4', DATA / 'assets/.import-1-1', DATA / 'imports/picked-1-1']
    for path in planted:
        path.write_bytes(b'interrupted')
    process, second = start()
    result = {'first_start_seconds': first, 'death': death, 'ctl_while_dead': refused['error'],
              'second_start_seconds': second, 'events': events(process),
              'leftovers_removed': not any(path.exists() for path in planted)}
    assert result['events'] == ['STALE_SOCKET_REMOVED', 'LEFTOVERS_REMOVED'] and result['leftovers_removed'], result
    die(process, signal.SIGTERM)
    return result


def group_term():
    """A polite signal during a recording: the file is complete and the next start works."""
    results = []
    for container, sig, group in (('mkv', signal.SIGTERM, False), ('mp4', signal.SIGTERM, False),
                                  ('hybrid_mp4', signal.SIGTERM, False), ('mkv', signal.SIGINT, True)):
        process, _ = start()
        path = record(container)
        death = die(process, sig, group)
        assert death['exit'] == 0 and not death['socket_left'], death
        media = decode(path, 'h264', 'aac')
        assert media['video_seconds'] >= 4 and abs(media['video_seconds'] - media['audio_seconds']) < .25, media
        assert not media['decode_errors'], media
        process, seconds = start()
        assert events(process) == [], events(process)
        die(process, signal.SIGTERM)
        results.append({'container': container, 'signal': sig.name, 'whole_group': group, 'death': death,
                        'media': media, 'next_start_seconds': seconds})
        print(json.dumps(results[-1]))
    return results


def frontmost():
    asn = subprocess.run(['lsappinfo', 'front'], capture_output=True, text=True).stdout.strip()
    info = subprocess.run(['lsappinfo', 'info', '-only', 'pid', asn], capture_output=True, text=True).stdout
    return info.strip()


def group_second():
    """A second launch is refused at once; the first keeps recording."""
    process, _ = start()
    path = record(seconds=2)
    subprocess.run(['open', '-a', 'Finder'], check=True)
    time.sleep(1)
    inode, front = SOCKET.stat().st_ino, frontmost()
    assert str(process.pid) not in front, front
    begin = time.monotonic()
    second = subprocess.run([str(APP)], capture_output=True, text=True, timeout=30)
    seconds = round(time.monotonic() - begin, 2)
    time.sleep(2)
    state = ctl()['state']
    result = {'exit': second.returncode, 'stderr': second.stderr.strip(), 'seconds': seconds, 'first_pid': process.pid,
              'front_before': front, 'front_after': frontmost(), 'same_socket': SOCKET.stat().st_ino == inode,
              'first_phase': state['outputs']['recording']['phase']}
    assert result['exit'] == 1 and 'ALREADY_RUNNING' in result['stderr'] and str(process.pid) in result['stderr'], result
    assert result['same_socket'] and state['pid'] == process.pid and result['first_phase'] == 'active', result
    # Behind a locked screen no application can come forward.
    locked = 'CGSSessionScreenIsLocked"=Yes' in subprocess.run(['ioreg', '-n', 'Root', '-d1'], capture_output=True, text=True).stdout
    result['came_forward'] = 'not checked: screen locked' if locked else str(process.pid) in result['front_after']
    assert result['came_forward'], result
    die(process, signal.SIGTERM)
    result['media'] = decode(path, 'h264', 'aac')
    return result


def group_race():
    """Six launches at once over a stale socket: one Motive."""
    process, _ = start()
    die(process)
    launched = [launch() for _ in range(6)]
    end = time.monotonic() + 20
    while time.monotonic() < end and sum(p.poll() is None for p in launched) > 1:
        time.sleep(.1)
    time.sleep(1)
    alive = [p for p in launched if p.poll() is None]
    result = {'alive': len(alive), 'others': [[p.returncode, events(p)] for p in launched if p not in alive]}
    assert len(alive) == 1, result
    ready(alive[0])
    result['death'] = die(alive[0], signal.SIGTERM)
    return result


HARNESS = r'''
#import <AppKit/AppKit.h>
#include <stdbool.h>
void motive_lifecycle_handle_signals(void);bool motive_lifecycle_take_termination(void);
int main(int c,char **v) {motive_lifecycle_handle_signals();puts("ready");fflush(stdout);
 bool attended=c>1;for(;;){usleep(20000);if(attended && motive_lifecycle_take_termination()){puts("taken");fflush(stdout);}}}
'''


def group_signals():
    """The real native/lifecycle.m with an owner that never reacts, or never finishes."""
    results = {}
    with tempfile.TemporaryDirectory() as folder:
        source, program = pathlib.Path(folder) / 'main.m', pathlib.Path(folder) / 'harness'
        source.write_text(HARNESS)
        subprocess.run(['clang', '-fobjc-arc', '-Wno-deprecated-declarations', '-framework', 'AppKit', str(source),
                        str(ROOT / 'native/lifecycle.m'), '-o', str(program)], check=True)
        for name, args, pauses in (('frozen_owner', [], [0]), ('repeated', ['attended'], [0, 1.5]),
                                   ('delivered_twice', ['attended'], [0, .1])):
            p = subprocess.Popen([str(program), *args], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            assert p.stdout.readline() == 'ready\n'
            begin = time.monotonic()
            for pause in pauses:
                time.sleep(pause)
                p.send_signal(signal.SIGTERM)
            try:
                p.wait(20 if name == 'frozen_owner' else 3)
            except subprocess.TimeoutExpired:
                p.kill()
                p.wait()
            results[name] = {'exit': p.returncode, 'seconds': round(time.monotonic() - begin, 1), 'stderr': p.stderr.read().strip()}
    assert results['frozen_owner']['exit'] == -signal.SIGTERM and 14 < results['frozen_owner']['seconds'] < 18, results
    assert results['repeated']['exit'] == -signal.SIGTERM and results['repeated']['seconds'] < 3, results
    assert results['delivered_twice']['exit'] == -signal.SIGKILL, results  # still closing: only our own kill ended it
    return results


def group_cycles():
    """Kill and restart: idle, while still starting, and while recording."""
    results = []
    for cycle in range(CYCLES):
        kind = ('idle', 'recording', 'starting', 'idle')[cycle % 4]
        process = launch()
        path = None
        if kind == 'starting':
            time.sleep(random.uniform(.05, 1.5))
        else:
            seconds = ready(process)
            path = record(seconds=2) if kind == 'recording' else None
        death = die(process)
        process, seconds = start()
        item = {'cycle': cycle + 1, 'killed': kind, 'socket_left': death['socket_left'], 'back_in_seconds': seconds,
                'events': events(process)}
        if path:
            # The orphaned muxer sees its pipe close and writes the end of the file.
            time.sleep(1)
            item['media'] = decode(path, 'h264', 'aac')
        die(process)
        results.append(item)
        print(json.dumps(item), flush=True)
    process, _ = start()
    die(process, signal.SIGTERM)
    return results


if __name__ == '__main__':
    OUT.mkdir(parents=True, exist_ok=True)
    listing = subprocess.run(['ps', '-axo', 'pid=,command='], capture_output=True, text=True).stdout
    assert str(APP) not in listing, 'This checkout already runs a Motive'
    for name in sys.argv[1:] or ['kill', 'term', 'second', 'race', 'signals', 'cycles']:
        try:
            result = globals()['group_' + name]()
        finally:
            for process in LAUNCHED:
                if process.poll() is None:
                    process.kill()
            LAUNCHED.clear()
        (OUT / f'clean-start-{name}.json').write_text(json.dumps(result, indent=1, ensure_ascii=False))
        print(name, 'PASS', json.dumps(result, ensure_ascii=False), flush=True)
