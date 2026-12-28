#!/usr/bin/env python3
"""H23: what makes macOS stop updating a captured window? Bare ScreenCaptureKit.

Runs MOTIVE's two own AppKit fixtures and the bare probe (no OBS, no MOTIVE
core) through focus, occlusion, minimize, hide and Space changes, and reports
for each phase the SCK status, the decoded counter and the WindowServer state.
Changes no preference, launches no foreign app and stops only its own children.
Waits for an idle keyboard/mouse first: every phase takes the focus.
"""
import argparse
import ctypes
import json
from pathlib import Path
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[1]
H14 = ROOT / 'target/H14CollectionFixture.app/Contents/MacOS/MotiveCollectionFixture'
H21 = ROOT / 'target/H21CaptureFixture.app/Contents/MacOS/MotiveH21CaptureFixture'
PROBE = ROOT / 'target/h23_sck_probe'


def rows(path):
    return [json.loads(x) for x in path.read_text().split('\n')[:-1] if x]


def idle_seconds():
    cg = ctypes.CDLL('/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics')
    cg.CGEventSourceSecondsSinceLastEventType.restype = ctypes.c_double
    cg.CGEventSourceSecondsSinceLastEventType.argtypes = [ctypes.c_int, ctypes.c_uint32]
    return cg.CGEventSourceSecondsSinceLastEventType(0, 0xffffffff)


def wait_idle(needed, limit):
    deadline = time.monotonic() + limit
    while idle_seconds() < needed:
        if time.monotonic() > deadline:
            raise SystemExit('BLOCKED: the Mac is in use; no focus was taken')
        time.sleep(1)


def stage_manager():
    """Read-only. Absent key means the feature was never switched on."""
    done = subprocess.run(['defaults', 'read', 'com.apple.WindowManager', 'GloballyEnabled'],
                          capture_output=True, text=True)
    return done.stdout.strip() == '1'


def wait_row(path, predicate, what, seconds=10):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        found = next((r for r in rows(path) if predicate(r)), None)
        if found:
            return found
        time.sleep(.1)
    raise SystemExit('BLOCKED: ' + what)


def activate(app):
    subprocess.run(['/usr/bin/open', '-a', str(app.parents[2])], check=True)


def mission_control():
    subprocess.run(['/usr/bin/open', '-a', 'Mission Control'], check=True)


def summarize(samples, start, end):
    """Interior of a phase: the first 1.5 s belong to the transition."""
    inside = [s for s in samples if start + 1.5 <= s['uptime_s'] <= end]
    if len(inside) < 5:
        return {'samples': len(inside), 'verdict': 'INCONCLUSIVE'}
    first, last = inside[0], inside[-1]
    ticks = last['counter'] - first['counter']
    seconds = last['uptime_s'] - first['uptime_s']
    windows = [s['window'] for s in inside if s['window']]
    painted = sorted({tuple(s['geometry']['painted']) for s in inside if s['geometry']})
    return {'samples': len(inside), 'painted': painted[:4], 'seconds': round(seconds, 2),
            'statuses': sorted({s['status'] for s in inside}),
            'surfaces': last['surfaces'] - first['surfaces'], 'counter_ticks': ticks,
            'expected_ticks': round(seconds * 10), 'max_content_age_s': round(max(s['content_age_s'] or 0 for s in inside), 2),
            'frontmost_pids': sorted({s['frontmost_pid'] for s in inside}),
            'on_screen': sorted({bool(w['on_screen']) for w in windows}),
            'bounds': sorted({(w['bounds']['Width'], w['bounds']['Height']) for w in windows}),
            'verdict': 'ADVANCING' if ticks >= seconds * 8 else 'FROZEN' if ticks <= 1 else 'PARTIAL'}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--target', choices=['h14', 'h21'], default='h14')
    parser.add_argument('--arm', choices=['default', 'join-all'], default='default')
    parser.add_argument('--plan', choices=['windows', 'clients', 'stage'], default='windows', help='h21 target only; stage is the owner\'s Stage Manager check')
    parser.add_argument('--require-stage-manager', action='store_true',
                        help='Stop unless Stage Manager is on; it is never switched here')
    parser.add_argument('--seconds', type=float, default=6)
    parser.add_argument('--idle', type=float, default=20)
    parser.add_argument('--idle-limit', type=float, default=480)
    args = parser.parse_args()
    out = args.output.absolute()
    if args.require_stage_manager and not stage_manager():
        raise SystemExit('BLOCKED: Stage Manager is off; only the owner can turn it on')
    out.mkdir(parents=True)
    wait_idle(args.idle, args.idle_limit)
    children, phases, report = [], [], {}

    def launch(binary, arguments, name, **kwargs):
        log = (out / f'{name}.jsonl').open('x')
        errors = (out / f'{name}.stderr').open('x')
        child = subprocess.Popen([str(binary), *map(str, arguments)], stdout=log, stderr=errors, text=True, **kwargs)
        errors.close()
        children.append((child, log))
        return child

    try:
        h21 = launch(H21, ['--seconds', 300], 'h21', stdin=subprocess.PIPE)
        ready21 = wait_row(out / 'h21.jsonl', lambda r: r.get('windows') and all(w['bounds'] for w in r['windows']), 'h21 fixture')
        h14 = launch(H14, ['--collection-arm', args.arm], 'h14')
        ready14 = wait_row(out / 'h14.jsonl', lambda r: r.get('event') == 'window_state' and r['cg_own_window_metadata'], 'h14 fixture')
        time.sleep(1)

        def command(text):
            h21.stdin.write(text + '\n')
            h21.stdin.flush()

        if args.target == 'h14':
            pid, window, app, other = h14.pid, ready14['window_id'], H14, H21
            plan = [('target_front', lambda: activate(app)), ('other_app_front', lambda: activate(other)),
                    ('target_front_2', lambda: activate(app)),
                    # Borderless, screen-sized, status-level: hides the target completely.
                    ('fully_covered', lambda: command('cover 1')),
                    ('uncovered', lambda: (command('close 1'), activate(app))),
                    ('other_fullscreen_space', lambda: command('fullscreen 0')),
                    ('space_return', lambda: command('fullscreen 0'))]
        elif args.plan == 'stage':
            # The H17 sequence. --arm changes the window that TAKES the focus, so
            # join-all asks whether a studio window that joins every app's stage
            # leaves the captured window alone.
            pid, window, app, other = h21.pid, ready21['windows'][0]['window_id'], H21, H14
            plan = [('target_front', lambda: activate(app)), ('other_app_front', lambda: activate(other)),
                    ('target_return', lambda: activate(app))]
        elif args.plan == 'clients':
            pid, window, app, other = h21.pid, ready21['windows'][0]['window_id'], H21, H14
            plan = [('target_front', lambda: activate(app)),
                    ('second_client_runs', lambda: launch(PROBE, [pid, window, args.target, args.seconds - 1], 'second')),
                    ('second_client_gone', lambda: None)]
        else:
            pid, window, app, other = h21.pid, ready21['windows'][0]['window_id'], H21, H14
            plan = [('target_front', lambda: activate(app)), ('other_app_front', lambda: activate(other)),
                    # Shrinks every window while it stays on screen; an Apple view, not a preference.
                    ('mission_control', mission_control), ('mission_control_closed', mission_control),
                    ('minimized', lambda: command('minimize 0')),
                    # A brand-new stream on the same window: would re-creating it help?
                    ('minimized_second_stream', lambda: launch(PROBE, [pid, window, args.target, args.seconds - 1], 'second')),
                    ('restored', lambda: command('restore 0'))]
        probe = launch(PROBE, [pid, window, args.target, len(plan) * args.seconds + 6], 'probe')
        started = wait_row(out / 'probe.jsonl', lambda r: r['event'] in ('started', 'refused'), 'probe start')
        if started['event'] == 'refused' or started['error'] is not None:
            raise SystemExit(f'BLOCKED: {started}')
        for name, action in plan:
            start = rows(out / 'probe.jsonl')[-1]['uptime_s']
            action()
            time.sleep(args.seconds)
            phases.append((name, start, rows(out / 'probe.jsonl')[-1]['uptime_s']))
        probe.wait(timeout=20)
        log = rows(out / 'probe.jsonl')
        samples = [r for r in log if r['event'] == 'sample']
        report = {'target': args.target, 'arm': args.arm, 'stage_manager': stage_manager(),
                  'target_pid': pid, 'other_pid': (h21 if args.target == 'h14' else h14).pid,
                  'phases': {n: summarize(samples, a, b) for n, a, b in phases},
                  'second_stream': rows(out / 'second.jsonl') if (out / 'second.jsonl').exists() else None,
                  'edges': [r for r in log if r['event'] not in ('sample',)]}
    finally:
        for child, log in reversed(children):
            if child.poll() is None:
                child.terminate()
                child.wait(timeout=10)
            log.close()
    (out / 'report.json').write_text(json.dumps(report, indent=2) + '\n')
    for name, phase in report['phases'].items():
        print(name, json.dumps(phase))


if __name__ == '__main__':
    sys.exit(main())
