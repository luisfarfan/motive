#!/usr/bin/env python3
"""H24: does macOS throttle Motive while it is producing and nobody can see it?

Starts one development owner from this checkout (data and socket under ./var),
puts it in one scenario and, unless --state visible, hides it:

  idle       the project as it starts: no capture, no output
  capture    a window capture of the project's own fixture window, on Program
  capture-lost  the same, and then the fixture quits: the capture stays on
             Program with nothing to capture, waiting for its window
  recording  a local recording of the starting scene
  replay     the replay buffer running
  levels     no waiting: the fixture capture, then a recording on top of it, then
             the recording stopped, noting after each step what the owner says
             it told macOS and which power assertions it holds

Hiding uses NSRunningApplication through scripts/fixtures/h24_app_state.m,
which acts only on the pid and executable started here and needs no
permission. It is the state this script can produce; a locked screen is not,
so each observation also notes whether the screen happened to be locked.

While it waits, the run sends `status` at a steady rhythm and every few
seconds notes the owner's thread priorities (ps -M: 4 on every thread is the
throttled band), its power assertions (pmset -g assertions) and the frame
counters of libobs. A recording is decoded afterwards with ffprobe.

The only thing captured is the window of the project's own fixture: no
display, camera, microphone or network, and no other Motive instance. Only the
processes started here are stopped, by pid. Results stay in the ignored ./var
directory.

Verifier scripts that only need an owner that answers fast can start it with
`-NSAppSleepDisabled YES` (--app-nap off here): the Cocoa argument domain,
this process only, no preference written.
"""
import argparse
import hashlib
import json
import os
import pathlib
import re
import shutil
import socket
import subprocess
import sys
import time

ROOT = pathlib.Path(__file__).resolve().parents[1]
DATA = ROOT / 'var'
SOCKET = DATA / 'run/motive.sock'
OBS = ROOT / '.deps/OBS.app/Contents'
HELPER_SOURCE = ROOT / 'scripts/fixtures/h24_app_state.m'
HELPER = ROOT / 'target/h24_app_state'
# Two plain windows of our own, drawn by scripts/fixtures/h21_capture_app.m
# (built by scripts/fixtures/build_h23_fixtures.py). It captures nothing.
FIXTURE = ROOT / 'target/H21CaptureFixture.app/Contents/MacOS/MotiveH21CaptureFixture'
NO_REPLY = 30   # seconds a client waits; the control thread answers TIMEOUT after 5
CAPTURES = ('window', 'display', 'application', 'camera')


def helper():
    if not HELPER.exists() or HELPER.stat().st_mtime < HELPER_SOURCE.stat().st_mtime:
        HELPER.parent.mkdir(parents=True, exist_ok=True)
        subprocess.run(['clang', '-arch', 'arm64', '-mmacosx-version-min=15.0', '-fobjc-arc', '-fblocks', '-Wall', '-Wextra',
                        '-Werror', '-Wno-deprecated-declarations', '-framework', 'AppKit', '-framework', 'CoreGraphics',
                        str(HELPER_SOURCE), '-o', str(HELPER)], check=True)


class Owner:
    def __init__(self, binary, out, awake):
        assert binary.is_file(), f'Build first: {binary} is missing'
        assert not SOCKET.exists(), f'{SOCKET} exists: another owner uses this checkout'
        # The OBS muxer plugin starts obs-ffmpeg-mux beside the executable, and
        # the helper resolves FFmpeg through ../Frameworks (as scripts/bundle.py).
        mux, frameworks = binary.parent / 'obs-ffmpeg-mux', binary.parent.parent / 'Frameworks'
        if not mux.exists():
            shutil.copy2(OBS / 'MacOS/obs-ffmpeg-mux', mux)
        if not frameworks.exists():
            frameworks.symlink_to(OBS / 'Frameworks', target_is_directory=True)
        env = {k: v for k, v in os.environ.items() if not k.startswith('DYLD_')}
        self.binary, self.out = binary, out
        self.log = (out / 'owner.log').open('x')
        arguments = ['-NSAppSleepDisabled', 'YES'] if awake else []
        self.process = subprocess.Popen([str(binary)] + arguments, cwd=ROOT, env=env, stdout=self.log, stderr=self.log)
        self.pid, self.started = self.process.pid, time.monotonic()
        try:
            deadline = time.monotonic() + 180
            while True:   # the socket exists before the core answers its first command
                assert self.process.poll() is None, 'Owner exited at startup; see owner.log'
                assert time.monotonic() < deadline, 'Owner startup timeout'
                if SOCKET.exists():
                    try:
                        reply, _ = self.once('status')
                        if reply.get('ok') is True:
                            break
                    except (OSError, ValueError):
                        pass
                time.sleep(.25)
            assert reply['state']['pid'] == self.pid, 'Control socket belongs to another process'
            self.ready_s = round(time.monotonic() - self.started, 2)
        except BaseException:
            self.stop()
            raise

    def at(self):
        return round(time.monotonic() - self.started, 2)

    def once(self, op, **args):
        started = time.monotonic()
        try:
            with socket.socket(socket.AF_UNIX) as channel:
                channel.settimeout(NO_REPLY)
                channel.connect(str(SOCKET))
                assert channel.getsockopt(0, 2) == self.pid, 'Connected peer is not the owner started here'
                channel.sendall((json.dumps({'command': {'op': op, **args}, 'origin': 'cli'}) + '\n').encode())
                with channel.makefile('rb') as response:
                    value = json.loads(response.readline(8 * 1024 * 1024))
        except TimeoutError:
            # Not even the control thread's own TIMEOUT arrived: the process is not running.
            value = {'ok': False, 'error': {'code': 'NO_REPLY'}}
        return value, time.monotonic() - started

    def call(self, op, late_ok=False, **args):
        """A command that must succeed. A read is repeated after TIMEOUT; a mutation never is.

        late_ok: a throttled owner may miss the 5 s answer window and still apply
        the command when it gets to it. The caller then waits for the effect.
        """
        for _ in range(8 if op in ('status', 'devices') else 1):
            value, seconds = self.once(op, **args)
            code = (value.get('error') or {}).get('code')
            with (self.out / 'operations.jsonl').open('a') as log:
                log.write(json.dumps({'at_s': self.at(), 'op': op, 'args': args, 'seconds': round(seconds, 3), 'code': code}) + '\n')
            if code != 'TIMEOUT':
                break
            time.sleep(1)
        if late_ok and code == 'TIMEOUT':
            return None
        assert value.get('ok') is True, f'{op} rejected: {value.get("error")}'
        return value['state'] if 'state' in value else value

    def wait(self, ready, seconds, what):
        deadline = time.monotonic() + seconds
        while True:
            state = self.call('status')
            if ready(state):
                return state
            assert time.monotonic() < deadline, f'Timed out waiting for {what}'
            time.sleep(.25)

    def app(self, verb):
        """state, hide or unhide for this owner only (the helper checks pid and executable)."""
        done = subprocess.run([str(HELPER), verb, str(self.pid), str(self.binary)], capture_output=True, text=True)
        try:
            return json.loads(done.stdout)
        except ValueError:
            return {'error': done.stderr.strip() or 'NO_OUTPUT'}

    def stop(self):
        if self.process.poll() is None:
            try:
                self.once('shutdown')
                self.process.wait(30)
            except Exception:
                pass
        if self.process.poll() is None:
            self.process.terminate()   # only the pid started above
            try:
                self.process.wait(10)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait(10)
            # An owner that did not shut down leaves the socket it bound. It
            # is gone now, so this is the explicit cleanup the next run needs.
            SOCKET.unlink(missing_ok=True)
        self.log.close()
        return self.process.returncode


def priorities(pid):
    """Scheduler priority of each thread, main thread first (ps -M)."""
    listed = subprocess.run(['/bin/ps', '-M', '-p', str(pid), '-o', 'pri'], capture_output=True, text=True).stdout.split('\n')[1:]
    values = [int(found.group(1)) for found in (re.search(r'(\d+)[A-Z]?\s*$', line) for line in listed) if found]
    if not values:
        return None
    return {'main': values[0], 'highest': max(values), 'lowest': min(values), 'threads': len(values),
            'at_4_or_below': sum(v <= 4 for v in values)}


def assertions(pid):
    """Power assertions this pid holds, as `pmset -g assertions` lists them."""
    listed = subprocess.run(['/usr/bin/pmset', '-g', 'assertions'], capture_output=True, text=True).stdout.splitlines()
    held = []
    for line in listed:
        found = re.search(rf'pid {pid}\(.*?\): \[\S+\] \S+ (\S+) named: "(.*?)"', line)
        if found:
            held.append({'type': found.group(1), 'name': found.group(2)})
    return held


def quantile(values, q):
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, int(q * len(ordered)))] if ordered else None


def spread(values):
    if not values:
        return None
    return {'count': len(values), 'p50_ms': round(quantile(values, .5) * 1000, 1), 'p95_ms': round(quantile(values, .95) * 1000, 1),
            'p99_ms': round(quantile(values, .99) * 1000, 1), 'max_ms': round(max(values) * 1000, 1),
            'over_100ms': sum(v > .1 for v in values), 'over_1s': sum(v > 1 for v in values)}


def decode(path, fps):
    """Count the decoded video frames and the gaps between their timestamps."""
    done = subprocess.run(['ffprobe', '-v', 'error', '-select_streams', 'v:0', '-show_entries', 'frame=pts_time',
                           '-of', 'csv=p=0', str(path)], capture_output=True, text=True)
    stamps = [float(line.split(',')[0]) for line in done.stdout.split() if line.strip() and line.split(',')[0] not in ('N/A', '')]
    if done.returncode or len(stamps) < 2:
        return {'error': done.stderr.strip()[:300] or 'no frames decoded'}
    gaps = [b - a for a, b in zip(stamps, stamps[1:])]
    period = 1 / fps
    return {'frames': len(stamps), 'first_s': round(stamps[0], 3), 'last_s': round(stamps[-1], 3),
            'expected_frames': round((stamps[-1] - stamps[0]) * fps) + 1, 'period_ms': round(period * 1000, 2),
            'largest_gap_ms': round(max(gaps) * 1000, 2), 'gaps_over_1_5_periods': sum(g > 1.5 * period for g in gaps),
            'ffprobe_errors': done.stderr.strip()[:300]}


def counters(state):
    stats = state['stats']
    return {key: stats.get(key) for key in ('rendered_frames', 'lagged_frames', 'video_skipped_frames',
                                            'output_frames', 'output_dropped_frames', 'encoded_frames')}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--label', required=True, help='name of this run; results go to var/h24-process-activity/<label>')
    parser.add_argument('--binary', type=pathlib.Path, default=ROOT / 'target/debug/motive')
    parser.add_argument('--scenario', choices=['idle', 'capture', 'capture-lost', 'recording', 'replay', 'levels'], required=True)
    parser.add_argument('--state', choices=['hidden', 'visible'], default='hidden')
    parser.add_argument('--visible-seconds', type=float, default=10, help='time observed before hiding')
    parser.add_argument('--seconds', type=float, default=120, help='time observed after hiding (or after that, if visible)')
    parser.add_argument('--interval', type=float, default=.25, help='pause between one reply and the next status')
    parser.add_argument('--observe', type=float, default=3, help='seconds between two notes of priorities and assertions')
    parser.add_argument('--burners', type=int, default=0, help='busy processes started as load')
    parser.add_argument('--app-nap', choices=['default', 'off'], default='default',
                        help='off: start the owner with -NSAppSleepDisabled YES')
    parser.add_argument('--keep-media', action='store_true', help='keep the recording after it is decoded')
    args = parser.parse_args()

    binary = args.binary.resolve()
    assert ROOT in binary.parents, 'The owner must come from this checkout: it keeps its data and socket here'
    out = DATA / 'h24-process-activity' / args.label
    out.mkdir(parents=True)
    helper()
    report = {'label': args.label, 'binary': str(binary.relative_to(ROOT)),
              'binary_sha256': hashlib.sha256(binary.read_bytes()).hexdigest(),
              'commit': subprocess.run(['git', 'rev-parse', 'HEAD'], cwd=ROOT, capture_output=True, text=True).stdout.strip(),
              'scenario': args.scenario, 'state': args.state, 'app_nap': args.app_nap, 'burners': args.burners,
              'cpu_count': os.cpu_count(), 'load_average': {'before': [round(v, 2) for v in os.getloadavg()]}}
    owner, fixture, burners, code = None, None, [], None
    try:
        owner = Owner(binary, out, args.app_nap == 'off')
        report['ready_s'] = owner.ready_s
        state = owner.call('status')
        fps = state['fps']
        report['fps'] = fps

        # --- scenario ---------------------------------------------------
        recording = None
        def step(name):
            time.sleep(2.5)   # the owner notes its activity once a second
            now = owner.call('status')
            return {'step': name, 'at_s': owner.at(), 'process_activity': now.get('process_activity'),
                    'assertions': assertions(owner.pid), 'priority': priorities(owner.pid)}
        steps = [step('started')] if args.scenario == 'levels' else None
        if args.scenario in ('capture', 'capture-lost', 'levels'):
            assert FIXTURE.is_file(), 'Build first: scripts/fixtures/build_h23_fixtures.py'
            lifetime = int(args.visible_seconds + args.seconds) + 180
            fixture_log = (out / 'fixture.jsonl').open('x')
            fixture = subprocess.Popen([str(FIXTURE), '--seconds', str(lifetime)], stdin=subprocess.PIPE,
                                       stdout=fixture_log, stderr=subprocess.DEVNULL, text=True)
            deadline = time.monotonic() + 60
            while True:   # the fixture prints its windows once they exist
                rows = [json.loads(line) for line in (out / 'fixture.jsonl').read_text().splitlines() if line.startswith('{')]
                shown = next((r['windows'] for r in rows if r.get('windows')), None)
                listed = owner.call('devices')['devices']['windows'] if shown else []
                test = next((w for w in listed if w['id'] == shown[0]['window_id'] and w['pid'] == fixture.pid), None) if shown else None
                if test:
                    break
                assert fixture.poll() is None, 'The fixture exited before showing a window'
                assert time.monotonic() < deadline, 'The fixture window never appeared in the inventory'
                time.sleep(.5)
            report['fixture'] = {'pid': fixture.pid, 'window_id': test['id'], 'bundle_id': test['bundle_id']}
            scene = state['project']['graph']['active_scene']
            owner.call('add_source', late_ok=True, scene_id=scene, name='H24 ventana controlada',
                       source={'kind': 'window', 'window_id': test['id']})
            state = owner.wait(lambda s: any(x.get('kind') == 'window' and x.get('active') for x in s['sources']), 90,
                               'the window capture to be active')
            if args.scenario == 'capture-lost':
                time.sleep(3)   # let the capture deliver first
                fixture.terminate()   # only the pid started above
                fixture.wait(10)
                report['fixture']['quit_at_s'] = owner.at()
        if args.scenario == 'levels':
            steps.append(step('capture on stage'))
            media = pathlib.Path(owner.call('start_recording')['output_path'])
            assert DATA in media.parents, f'recording outside this checkout: {media}'
            owner.wait(lambda s: s['outputs']['recording']['phase'] == 'active', 30, 'the recording to be active')
            steps.append(step('recording on top'))
            owner.call('stop_output')
            owner.wait(lambda s: s['output'] in ('idle', 'error') and not s['output_lifecycle']['native_busy'], 60,
                       'the recording to finish')
            steps.append(step('recording stopped'))
            media.unlink(missing_ok=True)   # written by this run, inside this checkout
            report['steps'] = steps
            args.visible_seconds, args.seconds, args.state = 0, 0, 'visible'
        elif args.scenario == 'recording':
            recording = pathlib.Path(owner.call('start_recording')['output_path'])
            assert DATA in recording.parents, f'recording outside this checkout: {recording}'
            state = owner.wait(lambda s: s['outputs']['recording']['phase'] == 'active', 30, 'the recording to be active')
        elif args.scenario == 'replay':
            owner.call('configure_replay_buffer', duration_seconds=20, memory_limit_mb=256)
            owner.call('start_replay_buffer')
            state = owner.wait(lambda s: s['outputs']['replay_buffer']['phase'] == 'active', 30, 'the replay buffer to be active')
        report['sources'] = [{'kind': x.get('kind'), 'active': x.get('active')} for x in state['sources']]
        report['captures_active'] = sum(1 for x in state['sources'] if x.get('kind') in CAPTURES and x.get('active'))

        burners = [subprocess.Popen([sys.executable, '-c', 'while True: pass']) for _ in range(args.burners)]

        # --- observation ------------------------------------------------
        observations, replies, hidden_at = [], [], None
        started = time.monotonic()
        hide_at = started + args.visible_seconds if args.state == 'hidden' else None
        deadline = started + args.visible_seconds + args.seconds
        next_note = started
        with (out / 'status.jsonl').open('x') as log:
            while time.monotonic() < deadline:
                if hide_at and hidden_at is None and time.monotonic() >= hide_at:
                    report['hide'] = owner.app('hide')
                    hidden_at = time.monotonic()
                    report['hidden_at_s'] = owner.at()
                reply, seconds = owner.once('status')
                row = {'at_s': owner.at(), 'seconds': round(seconds, 4), 'ok': reply.get('ok') is True,
                       'code': (reply.get('error') or {}).get('code'), 'hidden': hidden_at is not None}
                log.write(json.dumps(row) + '\n')
                log.flush()
                replies.append(row)
                if time.monotonic() >= next_note:
                    note = {'at_s': owner.at(), 'since_hide_s': round(time.monotonic() - hidden_at, 1) if hidden_at else None,
                            'priority': priorities(owner.pid), 'app': owner.app('state'), 'assertions': assertions(owner.pid)}
                    if reply.get('ok') is True:
                        note['counters'] = counters(reply['state'])
                        note['process_activity'] = reply['state'].get('process_activity')
                        note['capture_health'] = [{k: v for k, v in x.items() if not isinstance(v, (dict, list))}
                                                  for x in reply['state']['sources'] if x.get('kind') in CAPTURES]
                    observations.append(note)
                    next_note = time.monotonic() + args.observe
                time.sleep(args.interval)
        report['observations'] = observations
        report['load_average']['after'] = [round(v, 2) for v in os.getloadavg()]
        for burner in burners:
            burner.terminate()

        def phase(hidden):
            rows = [r for r in replies if r['hidden'] is hidden]
            return {'status': spread([r['seconds'] for r in rows]),
                    'timeouts': sum(r['code'] == 'TIMEOUT' for r in rows), 'no_reply': sum(r['code'] == 'NO_REPLY' for r in rows)}
        report['while_visible'], report['while_hidden'] = phase(False), phase(True) if hidden_at else None

        noted = [n for n in observations if n['priority'] and (n['since_hide_s'] is not None or args.state == 'visible')]
        throttled = [n for n in noted if n['priority']['highest'] <= 4]
        report['thread_priority'] = {
            'before_hide': next((n['priority'] for n in observations if n['since_hide_s'] is None and n['priority']), None),
            'last': noted[-1]['priority'] if noted else None,
            'notes_after_hide': len(noted), 'notes_all_threads_at_4': len(throttled),
            'first_all_at_4_since_hide_s': throttled[0]['since_hide_s'] if throttled and hidden_at else None,
            'main_thread_series': [[n['since_hide_s'] if hidden_at else n['at_s'], n['priority']['main'], n['priority']['highest']]
                                   for n in noted]}
        report['capture_health_last'] = next(([x for x in n['capture_health']] for n in observations[::-1] if 'capture_health' in n), None)
        report['screen_locked_in_any_note'] = any((n['app'] or {}).get('screen_locked') for n in observations)
        report['app_hidden_last'] = (observations[-1]['app'] or {}).get('hidden') if observations else None
        report['assertion_types_seen'] = sorted({a['type'] for n in observations for a in n['assertions']})
        first, last = (next((n['counters'] for n in seq if 'counters' in n), None) for seq in (observations, observations[::-1]))
        if first and last:
            report['counters'] = {'first': first, 'last': last,
                                  'delta': {k: (last[k] - first[k]) if isinstance(last[k], int) and isinstance(first[k], int) else None
                                            for k in first}}

        # --- teardown of the scenario -----------------------------------
        if args.scenario == 'recording':
            owner.call('stop_output')
            end = owner.wait(lambda s: s['output'] in ('idle', 'error') and not s['output_lifecycle']['native_busy'], 60,
                             'the recording to finish')
            report['recording'] = {'final_state': end['output'], 'failure': end['output_failure'],
                                   'bytes': recording.stat().st_size if recording.is_file() else None,
                                   'decoded': decode(recording, fps) if recording.is_file() else None}
            if recording.is_file():
                if args.keep_media:
                    shutil.move(recording, out / recording.name)
                else:
                    recording.unlink()   # written by this run, inside this checkout
        elif args.scenario == 'replay':
            owner.call('stop_replay_buffer')
            owner.wait(lambda s: not s['output_lifecycle']['native_busy'], 60, 'the replay buffer to stop')
        if args.scenario in ('recording', 'replay'):
            time.sleep(2.5)   # the owner notes its activity once a second
            after = owner.call('status')
            report['after_output'] = {'assertions': assertions(owner.pid), 'priority': priorities(owner.pid),
                                      'process_activity': after.get('process_activity')}
    finally:
        for burner in burners:
            if burner.poll() is None:
                burner.kill()
        if fixture and fixture.poll() is None:
            fixture.terminate()   # only the pid started above
            try:
                fixture.wait(10)
            except subprocess.TimeoutExpired:
                fixture.kill()
        if owner:
            code = owner.stop()
        report['owner_exit'] = code
        report['socket_left'] = SOCKET.exists()
        (out / 'report.json').write_text(json.dumps(report, indent=2) + '\n')
    print(json.dumps({k: v for k, v in report.items() if k != 'observations'}, indent=2))


if __name__ == '__main__':
    main()
