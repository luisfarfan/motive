#!/usr/bin/env python3
"""H23: record a controlled external window across repeated focus changes.

Runs this worktree's own debug build (data and socket under var/) from a private
bundle with its own identifier, so LaunchServices can never confuse it with the
owner's Motive. Captures one window of MOTIVE's H21 fixture, records MKV, changes
the focus fixture -> Motive -> fixture, optionally gives it to a third app or
minimizes and restores, then decodes the WHOLE file and reads the fixture's 16-bit counter out of the pixels.

--variant swaps only the mac-capture module, restoring it afterwards. Never
changes a preference or permission; stops only the processes it started, by pid.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import time

from h14_collection_helpers import decode_counter
from h23_scenarios import H14, H21, ROOT, activate, rows, stage_manager, wait_idle, wait_row
from verify_h14_collection import Client

MODULE = ROOT / 'target/mac-capture-h14/mac-capture.so'
SOCKET = ROOT / 'var/run/motive.sock'
FPS, STEP = 30, 6


def bundle():
    app = ROOT / 'target/h23/MotiveH23.app/Contents'
    (app / 'MacOS').mkdir(parents=True, exist_ok=True)
    shutil.copy2(ROOT / 'target/debug/motive', app / 'MacOS/motive')
    shutil.copy2(ROOT / '.deps/OBS.app/Contents/MacOS/obs-ffmpeg-mux', app / 'MacOS/obs-ffmpeg-mux')
    if not (app / 'Frameworks').exists():
        (app / 'Frameworks').symlink_to(ROOT / '.deps/OBS.app/Contents/Frameworks', target_is_directory=True)
    (app / 'Info.plist').write_bytes(plistlib.dumps({
        'CFBundleIdentifier': 'local.motive.h23verify', 'CFBundleName': 'Motive H23', 'CFBundleExecutable': 'motive',
        'CFBundlePackageType': 'APPL', 'CFBundleVersion': '1', 'LSMinimumSystemVersion': '15.0',
        'NSHighResolutionCapable': True, 'LSAppNapIsDisabled': True}))
    subprocess.run(['codesign', '--force', '--sign', '-', str(app.parent)], check=True, capture_output=True)
    return app / 'MacOS/motive'


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def replace(source, target):
    # A new inode: overwriting a signed library in place invalidates its pages.
    temporary = target.with_suffix('.tmp')
    shutil.copy2(source, temporary)
    os.replace(temporary, target)


def counter_boxes():
    """Fixture window (600x272 points, 240 of content) scaled to fit 480x270."""
    height = 480 * 272 / 600
    top, content = (270 - height) / 2, 480 * 240 / 600
    boxes = []
    for bit in range(16):
        x, y = 480 * (0.07 + bit * 0.055), top + height - content * 0.275
        boxes.append((int(x) - 3, int(y) - 5, int(x) + 4, int(y) + 6))
    return boxes


def decode(path):
    full = subprocess.run(['ffmpeg', '-v', 'error', '-i', str(path), '-f', 'null', '-'], capture_output=True, text=True)
    probe = json.loads(subprocess.check_output(['ffprobe', '-v', 'error', '-count_frames', '-select_streams', 'v:0',
        '-show_entries', 'stream=nb_read_frames,width,height,codec_name:frame=pts_time', '-of', 'json', str(path)]))
    pts = [float(f['pts_time']) for f in probe['frames']]
    raw = subprocess.check_output(['ffmpeg', '-v', 'error', '-i', str(path), '-vf',
        f"select='not(mod(n\\,{STEP}))',scale=480:270,format=gray", '-fps_mode', 'passthrough', '-f', 'rawvideo', '-'])
    size, boxes = 480 * 270, counter_boxes()
    counters = [decode_counter(raw[i:i + size], 480, boxes) for i in range(0, len(raw), size)]
    return {'full_decode_exit': full.returncode, 'full_decode_errors': full.stderr[-400:], 'frames': len(pts),
            'stream': probe['streams'][0], 'max_pts_gap_ms': round(max(b - a for a, b in zip(pts, pts[1:])) * 1000, 1),
            'pts_increasing': all(b > a for a, b in zip(pts, pts[1:]))}, list(zip(pts[::STEP], counters))


def longest_repeat(samples):
    """Seconds the same counter stayed on screen, and what was shown."""
    best, start = 0.0, None
    for pts, value in samples:
        if value is None:
            continue
        if start is None or value != start[1]:
            start = (pts, value)
        best = max(best, pts - start[0])
    return round(best, 2)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--variant', choices=['motive', 'upstream'], default='motive')
    parser.add_argument('--cycles', type=int, default=3)
    parser.add_argument('--seconds', type=float, default=5)
    parser.add_argument('--minimize', action='store_true')
    parser.add_argument('--third-app', action='store_true', help='Also give the focus to the H14 fixture, then to Motive')
    parser.add_argument('--safe-scene', action='store_true', help='With --third-app: a safe scene is configured and must take over')
    parser.add_argument('--idle', type=float, default=20)
    parser.add_argument('--idle-limit', type=float, default=480)
    args = parser.parse_args()
    out = args.output.absolute()
    out.mkdir(parents=True)
    if SOCKET.exists():
        raise SystemExit('BLOCKED: another owner uses this worktree')
    build = ROOT / ('target/h23/module-motive.so')
    build.parent.mkdir(parents=True, exist_ok=True)
    binary = bundle()
    shutil.copy2(MODULE, build)
    report = {'status': 'FAIL', 'variant': args.variant, 'stage_manager': stage_manager(), 'binary_sha256': digest(binary),
              'cycles': args.cycles, 'phases': [], 'samples': []}
    owner = fixture = client = third = None
    handles = [(out / n).open('x') for n in ('owner.log', 'h21.jsonl', 'h21.stderr', 'h14.jsonl')]
    try:
        if args.variant == 'upstream':
            replace(ROOT / 'target/h20/mac-capture-upstream/mac-capture.so', MODULE)
        report['module_sha256'] = digest(MODULE)
        wait_idle(args.idle, args.idle_limit)
        owner = subprocess.Popen([str(binary)], cwd=ROOT, stdout=handles[0], stderr=handles[0])
        deadline = time.monotonic() + 30
        while client is None:
            try:
                client = Client(binary.parents[2], owner.pid, out)
                client.state()
            except (OSError, ValueError):
                client = None
                if owner.poll() is not None or time.monotonic() > deadline:
                    raise SystemExit('BLOCKED: own Motive did not start')
                time.sleep(.2)
        if args.third_app:
            third = subprocess.Popen([str(H14), '--collection-arm', 'default'], stdout=handles[3], stderr=handles[3])
            wait_row(out / 'h14.jsonl', lambda r: r.get('event') == 'window_state', 'third app')
        fixture = subprocess.Popen([str(H21), '--seconds', '300'], stdin=subprocess.PIPE, stdout=handles[1],
                                   stderr=handles[2], text=True)
        ready = wait_row(out / 'h21.jsonl', lambda r: r.get('windows') and all(w['bounds'] for w in r['windows']), 'fixture')
        window = ready['windows'][0]['window_id']
        client.call('configure_video', video={'version': 1, 'resolution': 'full_hd1080', 'fps': FPS, 'coordinate_space': 'design960'})
        client.call('set_overlay', visible=False)
        client.call('add_audio_input', name='H23 tone', source={'kind': 'tone'})
        source_id, safe = 'main', None
        if args.safe_scene:
            safe = client.state()['project']['graph']['active_scene']
            client.call('configure_capture_fallback', scene_id=safe)
            scene = client.call('create_scene', name='H23 capture')['state']['project']['graph']['active_scene']
            added = client.call('add_source', scene_id=scene, name='H23 window', source={'kind': 'window', 'window_id': window})['state']
            source_id = next(s['id'] for s in added['project']['graph']['sources'] if s['name'] == 'H23 window')
        else:
            client.call('select_source', window_id=window)
        report['safe_scene'] = safe

        def main_source():
            return next(s for s in client.state()['sources'] if s['id'] == source_id)

        deadline = time.monotonic() + 15
        while not client.call('preflight_output', allow_error=True, target='recording').get('ok'):
            if time.monotonic() > deadline:
                raise SystemExit(f"BLOCKED: capture not ready: {main_source()}")
            time.sleep(.3)
        media = Path(client.call('start_output', target='recording')['state']['outputs']['recording']['path'])

        def command(text):
            fixture.stdin.write(text + '\n')
            fixture.stdin.flush()

        plan = []
        for cycle in range(args.cycles):
            plan += [(f'fixture_front_{cycle + 1}', fixture.pid, lambda: activate(H21)),
                     (f'motive_front_{cycle + 1}', owner.pid, lambda: activate(binary))]
        if args.third_app:
            plan += [('fixture_before_third', fixture.pid, lambda: activate(H21)),
                     ('third_app_front', third.pid, lambda: activate(H14)),
                     ('motive_after_third', owner.pid, lambda: activate(binary))]
        plan.append(('fixture_return', fixture.pid, lambda: activate(H21)))
        if args.minimize:
            plan += [('minimized', None, lambda: command('minimize 0')), ('restored', fixture.pid, lambda: command('restore 0'))]
        for name, expected, action in plan:
            action()
            start = time.monotonic()
            phase = {'name': name, 'expected_front_pid': expected, 'front': [], 'fixture_tick_start': rows(out / 'h21.jsonl')[-1]['windows'][0]['tick']}
            while time.monotonic() < start + args.seconds:
                focus = json.loads(subprocess.check_output([str(ROOT / 'target/MotiveFocusProbe'), str(expected or fixture.pid), str(window)]))
                state, source = client.state(), None
                source = next(s for s in state['sources'] if s['id'] == source_id)
                phase['front'].append(focus['frontmost_pid'])
                diagnostics = source['capture_diagnostics'] or {}
                report['samples'].append({'phase': name, 'delivery': source['capture_delivery'], 'notice': source['freshness_notice'],
                    'sck': {k: diagnostics.get(k) for k in ('phase', 'sample_status', 'status_counts', 'surface_samples', 'consumed_surface_samples',
                            'renders_with_texture', 'surface_age_ms', 'errors', 'last_error_code', 'picture', 'picture_empty_ms', 'picture_max_alpha')},
                    'recording': state['outputs']['recording']['phase'], 'attempt': state['outputs']['recording']['attempt_id'],
                    'scene': state['project']['graph']['active_scene'], 'fallbacks': state['capture_recovery']['attempt_count'],
                    'instances': state['transition']['source_instances_created'], 'window': focus['window']})
                time.sleep(.25)
            phase['fixture_tick_end'] = rows(out / 'h21.jsonl')[-1]['windows'][0]['tick']
            settled = phase['front'][len(phase['front']) // 3:]
            phase['focus_corroborated'] = expected is None or all(pid == expected for pid in settled)
            report['phases'].append(phase)
        client.call('stop_output_target', target='recording')
        deadline = time.monotonic() + 30
        while client.state()['outputs']['recording']['native_busy'] and time.monotonic() < deadline:
            time.sleep(.2)
        shutil.move(media, out / 'recording.mkv')
        report['status'] = 'RECORDED'
    finally:
        # Capture ends inside our owner first; then the fixture it was showing.
        if owner and owner.poll() is None:
            try:
                client.call('request_shutdown')
                owner.wait(timeout=20)
            except Exception:  # noqa: BLE001 - our own pid only
                owner.terminate()
                owner.wait(timeout=10)
        report['owner_exit'] = owner.returncode if owner else None
        if fixture and fixture.poll() is None:
            fixture.terminate()
            fixture.wait(timeout=10)
        if third and third.poll() is None:
            third.terminate()
            third.wait(timeout=10)
        for handle in handles:
            handle.close()
        if args.variant == 'upstream':
            replace(build, MODULE)
        (out / 'report.json').write_text(json.dumps(report, indent=1) + '\n')
    if args.safe_scene:
        media, _ = decode(out / 'recording.mkv')
        after = [s for s in report['samples'] if s['phase'] == 'third_app_front'][-3:] + [
            s for s in report['samples'] if s['phase'] in ('motive_after_third', 'fixture_return')]
        before = [s for s in report['samples'] if s['phase'] in ('fixture_front_1', 'motive_front_1', 'fixture_before_third')]
        checks = {'capture_before': all(s['scene'] != report['safe_scene'] and not s['fallbacks'] for s in before),
                  'safe_after': all(s['scene'] == report['safe_scene'] and s['fallbacks'] == 1 for s in after),
                  'output_kept': {(s['recording'], s['attempt']) for s in report['samples']} == {('active', report['samples'][0]['attempt'])},
                  'no_source_recreated': len({s['instances'] for s in report['samples']}) == 1,
                  'decodes': media['full_decode_exit'] == 0 and not media['full_decode_errors'] and media['pts_increasing']}
        report.update(media=media, checks=checks, status='PASS' if all(checks.values()) else 'FAIL')
        (out / 'report.json').write_text(json.dumps(report, indent=1) + '\n')
        print(report['status'], checks, media)
        return int(report['status'] != 'PASS')
    report['media'], samples = decode(out / 'recording.mkv')
    # The counter IS the fixture's clock (tick = 0.1 s): place each phase by content.
    # pts + offset = fixture time; frozen frames only lag, so the smallest offset wins.
    fresh = [value / 10 - pts for pts, value in samples if value]
    offset = max(fresh)
    for phase in report['phases']:
        a, b = phase['fixture_tick_start'] / 10 - offset + 1.2, phase['fixture_tick_end'] / 10 - offset - .3
        inside = [(p, v) for p, v in samples if a <= p <= b]
        values = [v for _, v in inside if v is not None]
        phase['pixels'] = {'frames': len(inside), 'undecodable': len(inside) - len(values),
                           'ticks': values[-1] - values[0] if values else None,
                           'expected_ticks': round((inside[-1][0] - inside[0][0]) * 10) if inside else None,
                           'longest_repeat_s': longest_repeat(inside)}
        mine = [s for s in report['samples'] if s['phase'] == phase['name']]
        phase['delivery'] = sorted({s['delivery'] for s in mine})
        phase['recording'] = sorted({s['recording'] for s in mine})
    report['longest_repeat_s'] = longest_repeat(samples)
    report['undecodable_frames'] = sum(v is None for _, v in samples)
    focus_ok = all(p['focus_corroborated'] for p in report['phases'])
    # Losing the picture is macOS's doing here; hiding it from status would be ours.
    for phase in report['phases']:
        mine = [s for s in report['samples'] if s['phase'] == phase['name']]
        phase['reported_empty'] = all(s['delivery'] == 'empty_picture' for s in mine[len(mine) // 2:])
    lossy = [p for p in report['phases'] if p['name'] in ('third_app_front', 'motive_after_third')]
    told = all(p['pixels']['ticks'] or p['reported_empty'] for p in lossy)
    false_alarm = any(p['reported_empty'] for p in report['phases'] if p not in lossy)
    moving = [p for p in report['phases'] if p['name'] != 'minimized' and p not in lossy]
    advancing = all(p['pixels']['ticks'] and p['pixels']['longest_repeat_s'] < 1 for p in moving)
    sound = report['media']['full_decode_exit'] == 0 and not report['media']['full_decode_errors'] and report['media']['pts_increasing']
    report['status'] = 'BLOCKED' if not focus_ok else 'PASS' if advancing and sound and told and not false_alarm else 'FAIL'
    (out / 'report.json').write_text(json.dumps(report, indent=1) + '\n')
    print(json.dumps({k: report[k] for k in ('status', 'variant', 'stage_manager', 'media', 'longest_repeat_s', 'undecodable_frames', 'owner_exit')}))
    for phase in report['phases']:
        print(phase['name'], phase['focus_corroborated'], phase['delivery'], phase['recording'], phase['pixels'], 'reported_empty=%s' % phase['reported_empty'])
    return int(report['status'] != 'PASS')


if __name__ == '__main__':
    raise SystemExit(main())
