#!/usr/bin/env python3
"""Real H23 scene transitions: one MKV per kind, decoded and measured.

Starts its own debug build from this checkout (never an installed or another
checkout's Motive), uses only the built-in pattern, shapes and a stinger drawn
here with ffmpeg, and stops only the process it started. Needs no capture,
microphone or camera permission. Recordings and frames stay in ignored var/.
"""
import argparse, json, pathlib, shutil, socket, subprocess, time
from concurrent.futures import ThreadPoolExecutor

ROOT = pathlib.Path(__file__).resolve().parents[1]
DATA = ROOT / 'var'
SOCKET = DATA / 'run/motive.sock'
BUILT = ROOT / 'target/debug/motive'
CONTENTS = ROOT / 'target/h23/Contents'   # Same layout as scripts/bundle.py.
EXE = CONTENTS / 'MacOS/motive'
OUT = DATA / f'evidence/h23-transitions-{time.time_ns()}'
W, H = 240, 135                    # Decoded frames are sampled at 1/4 scale.
DARK, RED, YELLOW = (14, 22, 36), (200, 30, 60), (240, 220, 40)
BLUE, GREEN = (0, 64, 255), (0, 200, 60)

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--skip-rtmp', action='store_true')
args = parser.parse_args()
analyses = []    # (name, function) pairs, run once Motive has exited.
report = {'ok': False, 'recordings': {}, 'contracts': [], 'exe': str(EXE)}


def run(*command, **kw):
    return subprocess.run([str(x) for x in command], check=True, capture_output=True, **kw).stdout


def ctl(op, expect=True, **fields):
    p = subprocess.run([str(EXE), 'ctl', json.dumps({'op': op, **fields})], capture_output=True, text=True)
    value = json.loads(p.stdout)
    assert value['ok'] == expect and (p.returncode == 0) == expect, value
    return value


def state():
    return ctl('status')['state']


def wait(predicate, timeout=15):
    end = time.monotonic() + timeout
    while True:
        s = state()
        if predicate(s):
            return s
        assert time.monotonic() < end, s
        time.sleep(.05)


def graph():
    return state()['project']['graph']


def configure(**transition):
    return ctl('configure_transition', transition=transition)['state']


def settled(scene):
    return wait(lambda s: s['project']['graph']['active_scene'] == scene
                and s['transition']['phase'] not in ('preparing', 'running'))


def rejected(code, op, **fields):
    error = ctl(op, expect=False, **fields)['error']
    assert error['code'] == code, error
    report['contracts'].append({'op': op, 'fields': fields, 'code': code})


def decode(path):
    """Strict full decode, stream facts, then every frame as small RGB."""
    probe = json.loads(run('ffprobe', '-v', 'error', '-count_frames', '-show_streams', '-show_format', '-of', 'json', path))
    video = next(s for s in probe['streams'] if s['codec_type'] == 'video')
    # One pass decodes video and audio; any decoder message is a failure.
    strict = subprocess.run(['ffmpeg', '-nostdin', '-v', 'error', '-xerror', '-i', str(path),
                             '-map', '0:v', '-fps_mode', 'passthrough', '-vf', f'scale={W}:{H}:flags=neighbor', '-pix_fmt', 'rgb24', '-f', 'rawvideo', '-',
                             '-map', '0:a', '-f', 'null', '-'], capture_output=True)
    assert strict.returncode == 0 and not strict.stderr, strict.stderr[:2000]
    raw = strict.stdout
    size = W * H * 3
    frames = [raw[i:i + size] for i in range(0, len(raw), size)]
    assert len(frames) == int(video['nb_read_frames']), (len(frames), video['nb_read_frames'])
    assert (video['width'], video['height']) == (960, 540), video
    times = json.loads(run('ffprobe', '-v', 'error', '-select_streams', 'v', '-show_entries',
                           'packet=pts_time', '-of', 'json', path))['packets']
    times = sorted(float(p['pts_time']) for p in times)
    facts = {'path': str(path.relative_to(ROOT)), 'codec': video['codec_name'], 'frames': len(frames),
             'seconds': float(probe['format']['duration']), 'strict_decode': 'ok',
             'max_frame_gap_ms': round(1000 * max(b - a for a, b in zip(times, times[1:])), 1)}
    return facts, frames


def near(pixel, color, tolerance=40):
    return max(abs(a - b) for a, b in zip(pixel, color)) <= tolerance


def at(frame, x, y):
    """Pixel at canvas coordinates 960x540."""
    i = (int(y) // 4 * W + int(x) // 4) * 3
    return tuple(frame[i:i + 3])


def share(frame, *colors):
    grid = [at(frame, x, y) for y in range(8, 540, 24) for x in range(8, 960, 24)]
    return sum(any(near(p, c) for c in colors) for p in grid) / len(grid)


# Everything except the pattern's moving square and the animated overlay.
FIXED = [(x, y) for y in range(8, 540, 24) for x in range(8, 960, 24)
         if not 224 <= y <= 316 and not (x <= 360 and y >= 428)]


def same(frame, reference, tolerance=20):    # H.264 residue reaches 15 levels.
    return all(near(at(frame, x, y), at(reference, x, y), tolerance) for x, y in FIXED)


def yellow_x(frame):
    """Centre of the block that belongs to scene B, on its own row."""
    xs = [x for x in range(0, 960, 4) if near(at(frame, x, 390), YELLOW)]
    return sum(xs) / len(xs) if xs else None


def spans(frames):
    """Frames that are neither scene A nor scene B: one run per transition."""
    first = frames[5]
    assert near(at(first, 100, 60), (33, 156, 135)) and near(at(first, 700, 480), DARK), 'must start on scene A'
    # Settled scene B: the middle one of the frames that already look like it,
    # not the first, which can still belong to the end of a transition.
    settled_b = [f for f in frames if share(f, RED, YELLOW) == 1 and near(at(f, 740, 390), YELLOW)
                 and near(at(f, 676, 390), RED) and near(at(f, 804, 390), RED)]
    assert settled_b, 'scene B never appears'
    second = settled_b[len(settled_b) // 2]
    kinds = ['A' if same(f, first) else 'B' if same(f, second) else '-' for f in frames]
    result, start = [], None
    for i, kind in enumerate(kinds + ['A']):
        if kind == '-' and start is None:
            start = i
        elif kind != '-' and start is not None:
            result.append((start, i, kinds[start - 1], kind))
            start = None
    return kinds, result


def save_png(name, path, indexes):
    pictures = []
    for n in indexes:
        png = OUT / f'{name}-frame{n:04d}.png'
        run('ffmpeg', '-nostdin', '-v', 'error', '-y', '-i', path, '-vf', f'select=eq(n\\,{n})', '-frames:v', '1', png)
        pictures.append(str(png.relative_to(ROOT)))
    return pictures


def record(name, a, b, config, check):
    """A → B → A inside one recording, with the same configured transition."""
    configure(kind='cut', duration_ms=0)
    ctl('select_scene', scene_id=a)
    settled(a)
    configured = configure(**config)['transition_configuration']
    assert configured['kind'] == config['kind'], configured
    started = ctl('start_recording')['state']
    wait(lambda s: s['output'] == 'recording')
    time.sleep(.6)
    events = []
    for scene in (b, a):
        ctl('select_scene', scene_id=scene)
        done = settled(scene)
        assert done['transition']['phase'] == 'completed' and done['output'] == 'recording', {k: done[k] for k in ('transition', 'output', 'output_failure', 'issues', 'last_fault', 'last_action', 'stats')}
        assert done['transition']['kind'] == config['kind'] and not done['issues'], done
        events.append(done['transition'])
        time.sleep(.6)
    ctl('stop_output')
    wait(lambda s: s['output'] == 'idle', 40)
    path = ROOT / started['output_path']    # An absolute output path wins.
    entry = report['recordings'][name] = {'path': str(path), 'configuration': configured, 'events': events}
    print('recorded', name, flush=True)

    def analyse():
        facts, frames = decode(path)
        entry.update(facts)
        _, runs = spans(frames)
        entry['runs'] = [{'first': s, 'frames': e - s, 'from': x, 'to': y} for s, e, x, y in runs]
        if runs:
            s, e = runs[0][:2]
            entry['pngs'] = save_png(name, path, sorted({s + (e - s) // 4, (s + e) // 2, s + 3 * (e - s) // 4}))
        entry['measured'] = check(frames, runs)
    analyses.append((name, analyse))


def timed(frames, runs, ms):
    """First run goes from A to B; its length matches the configured time."""
    s, e, before, after = runs[0]
    assert (before, after) == ('A', 'B') and any(r[2:] == ('B', 'A') for r in runs[1:]), runs
    # The first/last frame can be indistinguishable from the scene itself.
    assert ms / 1000 * 30 * .75 <= e - s <= ms / 1000 * 30 + 2, (e - s, ms)
    return frames[s:e]


def check_cut(frames, runs):
    assert not runs, runs    # spans() already required both scenes to appear.
    return {'intermediate_frames': 0}


def check_fade(frames, runs):
    colors = [at(f, 700, 480) for f in timed(frames, runs, 800)]
    assert len(set(colors)) >= 10 and all(b[0] >= a[0] - 6 for a, b in zip(colors, colors[1:])), colors
    return {'point_700_480': colors[::4]}


def check_slide(frames, runs):
    # Both pictures move left: B's block enters from the right and travels.
    xs = [x for x in map(yellow_x, timed(frames, runs, 800)) if x is not None]
    assert xs[0] - xs[-1] > 80 and all(b <= a + 4 for a, b in zip(xs, xs[1:])), xs
    return {'yellow_block_x': xs}


def check_swipe(frames, runs):
    # A leaves upwards and uncovers B, whose block never moves.
    middle = timed(frames, runs, 800)
    mixed = [f for f in middle if near(at(f, 480, 520), RED) and not near(at(f, 480, 4), RED)]
    xs = {x for x in map(yellow_x, middle) if x is not None}
    assert len(mixed) >= 8 and max(xs) - min(xs) <= 8, (len(mixed), xs)
    return {'frames_uncovering_from_below': len(mixed), 'yellow_block_x': sorted(xs)}


def check_color(frames, runs):
    shares = [round(share(f, BLUE), 2) for f in timed(frames, runs, 1000)]
    solid = [i for i, v in enumerate(shares) if v > .96]
    assert solid, shares
    peak = (solid[0] + solid[-1]) / 2
    assert .4 <= peak / len(shares) <= .6, shares
    return {'solid_color_share': shares, 'peak_position': round(peak / len(shares), 2)}


def check_iris(frames, runs):
    # The iris opens from the centre: B in the middle, A still at the corners.
    middle = [f for f in timed(frames, runs, 1000)
              if near(at(f, 480, 260), RED) and near(at(f, 100, 60), (33, 156, 135)) and near(at(f, 900, 500), DARK)]
    assert len(middle) >= 5, len(middle)
    return {'frames_with_B_centre_and_A_corners': len(middle)}


def check_stinger(frames, runs):
    s, e, before, after = runs[0]
    assert (before, after) == ('A', 'B'), runs
    clip = frames[s:e]
    cover = [share(f, GREEN) for f in clip]
    full = [i for i, c in enumerate(cover) if c > .97]
    # Transparency: the band shares the picture with A before the cut point and
    # with B after it. An opaque decode would show neither.
    over_a = [f for f in clip[:full[0]] if near(at(f, 40, 300), GREEN) and near(at(f, 930, 480), DARK)]
    over_b = [f for f in clip[full[-1] + 1:] if near(at(f, 930, 480), GREEN) and near(at(f, 40, 300), RED)]
    assert over_a and over_b, (len(over_a), len(over_b), cover)
    assert not any(near(at(f, 930, 480), RED) for f in clip[:full[0]]), 'B visible before the transition point'
    return {'band_cover': [round(c, 2) for c in cover], 'frames_over_A': len(over_a),
            'full_cover_frames': len(full), 'frames_over_B': len(over_b)}


def tone_level(path, frequency):
    """RMS dB of a narrow band; tells the stinger's own 3 kHz tone from the mix."""
    p = subprocess.run(['ffmpeg', '-nostdin', '-i', str(path), '-vn', '-af',
                        f'bandpass=f={frequency}:width_type=h:w=60,bandpass=f={frequency}:width_type=h:w=60,volumedetect',
                        '-f', 'null', '-'], capture_output=True, text=True, check=True)
    return float(p.stderr.split('max_volume:')[1].split('dB')[0])


def stinger_clip(path):
    """A green band crosses a transparent picture, covering it at 0.5 s of 1 s."""
    alpha = "if(lt(abs(X-(T*3-1)*320-160),180),255,0)"
    run('ffmpeg', '-nostdin', '-v', 'error', '-y',
        '-f', 'lavfi', '-i', f"color=c=0x00c83c:s=320x180:r=30:d=1,format=yuva420p,geq=lum='lum(X,Y)':cb='cb(X,Y)':cr='cr(X,Y)':a='{alpha}'",
        '-f', 'lavfi', '-i', 'sine=frequency=3000:sample_rate=48000:duration=1',
        '-c:v', 'libvpx-vp9', '-auto-alt-ref', '0', '-b:v', '1M', '-c:a', 'libopus', path)


def import_asset(path):
    shutil.copyfile(path, DATA / 'imports' / path.name)
    operation = ctl('import_asset', file_name=path.name)['result']['import']['operation_id']
    done = wait(lambda s: s['overlays']['import']['operation_id'] == operation
                and s['overlays']['import']['phase'] != 'running', 60)['overlays']['import']
    assert done['phase'] == 'completed', done
    return done['asset']


def contracts(a, b, asset):
    """H9 guarantees, repeated with the new kinds while recording."""
    stinger = dict(kind='stinger', asset_id=asset['id'], transition_point_ms=500)
    configure(kind='slide', duration_ms=300, direction='left')
    for bad in (dict(kind='slide', duration_ms=99, direction='left'), dict(kind='luma_wipe', duration_ms=500, image='../clock', invert=False, softness=3),
                dict(kind='fade_to_color', duration_ms=500, color=0, switch_point=100),
                {**stinger, 'transition_point_ms': asset['duration_ms']}):
        try:
            rejected('INVALID_TRANSITION', 'configure_transition', transition=bad)
        except AssertionError:
            raise AssertionError(f'accepted or mislabelled: {bad}')
    rejected('ASSET_UNAVAILABLE', 'configure_transition',
             transition={**stinger, 'asset_id': 'asset-' + '0' * 64})
    assert state()['transition_configuration']['kind'] == 'slide', 'a rejected setting must not replace the previous one'
    configure(**stinger)
    rejected('ASSET_IN_USE', 'remove_asset', asset_id=asset['id'])

    ctl('select_scene', scene_id=a)
    settled(a)
    started = ctl('start_recording')['state']
    wait(lambda s: s['output'] == 'recording')
    time.sleep(.5)
    cancelled = {}
    for config in (dict(kind='swipe', duration_ms=3000, direction='right', swipe_in=True), stinger):
        configure(**config)
        pending = ctl('select_scene', scene_id=b)['state']['transition']
        running = wait(lambda s: s['transition']['phase'] == 'running' and s['transition']['progress'] > .1)
        rejected('TRANSITION_BUSY', 'configure_transition', transition=dict(kind='cut', duration_ms=0))
        rejected('TRANSITION_BUSY', 'set_overlay_color', source_id='overlay', color=0x33e8b5)
        rejected('TRANSITION_BUSY', 'select_scene', scene_id=a)
        rejected('TRANSITION_OPERATION_MISMATCH', 'cancel_transition', operation_id=pending['operation_id'] - 1)
        s = ctl('cancel_transition', operation_id=pending['operation_id'])['state']
        assert s['transition']['phase'] == 'cancelled' and s['output'] == 'recording', s['transition']
        assert s['project']['graph']['active_scene'] == a
        cancelled[config['kind']] = {'running': running['transition'], 'cancelled': s['transition']}
        time.sleep(.6)
    # A stinger must play again, in full, right after being cancelled.
    ctl('select_scene', scene_id=b)
    again = settled(b)
    assert again['transition']['phase'] == 'completed', again['transition']
    time.sleep(.5)
    ctl('stop_output')
    wait(lambda s: s['output'] == 'idle', 40)

    def analyse():
        facts, frames = decode(ROOT / started['output_path'])
        covered = [i for i, f in enumerate(frames) if share(f, GREEN) > .97]
        # The cancelled one was cut before or around its cover; the last one is whole.
        report['cancellation'] = {**facts, 'states': cancelled, 'after_cancel': again['transition'], 'full_cover_frames': covered}
        assert any(i > len(frames) * .5 for i in covered) and share(frames[-2], RED, YELLOW) == 1, covered
    analyses.append(('cancellation', analyse))


def rtmp(a, b, asset):
    """Loopback only: a local ffmpeg receiver on 127.0.0.1."""
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        port = s.getsockname()[1]
    path = OUT / 'loopback.flv'
    with (OUT / 'receiver.log').open('w') as log:
        receiver = subprocess.Popen(['ffmpeg', '-nostdin', '-v', 'info', '-listen', '1', '-i',
                                     f'rtmp://127.0.0.1:{port}/live/motive', '-c', 'copy', str(path)],
                                    stdout=subprocess.DEVNULL, stderr=log)
    try:
        time.sleep(1)
        configure(kind='cut', duration_ms=0)
        ctl('select_scene', scene_id=a)
        settled(a)
        ctl('configure_stream', endpoint={'transport': 'rtmp', 'port': port})
        ctl('start_stream')
        wait(lambda s: s['output'] == 'streaming')
        time.sleep(1)
        kinds = [dict(kind='slide', duration_ms=600, direction='left'),
                 dict(kind='swipe', duration_ms=600, direction='up', swipe_in=False),
                 dict(kind='fade_to_color', duration_ms=600, color=0x0040ff, switch_point=50),
                 dict(kind='luma_wipe', duration_ms=600, image='iris', invert=False, softness=3),
                 dict(kind='stinger', asset_id=asset['id'], transition_point_ms=500)]
        for i, config in enumerate(kinds):
            configure(**config)
            target = b if i % 2 == 0 else a
            ctl('select_scene', scene_id=target)
            done = settled(target)
            assert done['transition']['phase'] == 'completed' and done['output'] == 'streaming', done['transition']
            time.sleep(.7)
        ctl('stop_output')
        end = wait(lambda s: s['output'] == 'idle', 40)
        receiver.wait(timeout=15)

        def analyse():
            facts, frames = decode(path)
            _, runs = spans(frames)
            report['rtmp_loopback'] = {**facts, 'runs': runs, 'final': end['transition']}
            changes = [r[2:] for r in runs if r[2] != r[3]]
            assert changes[:5] == [('A', 'B'), ('B', 'A'), ('A', 'B'), ('B', 'A'), ('A', 'B')], runs
        analyses.append(('rtmp_loopback', analyse))
    finally:
        if receiver.poll() is None:
            receiver.terminate()
            receiver.wait(timeout=10)


app = None
try:
    assert BUILT.is_file(), 'Build first'
    assert not SOCKET.exists(), f'Another instance or a stale socket owns {SOCKET}'
    OUT.mkdir(parents=True)
    # The OBS plugin looks for its muxer beside the executable, and the muxer
    # for its libraries in ../Frameworks. bundle.py refuses while any Motive
    # runs, even another checkout's, so lay out a private copy here.
    EXE.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(BUILT, EXE)
    shutil.copy2(ROOT / '.deps/OBS.app/Contents/MacOS/obs-ffmpeg-mux', EXE.parent / 'obs-ffmpeg-mux')
    if not (CONTENTS / 'Frameworks').exists():
        (CONTENTS / 'Frameworks').symlink_to(ROOT / '.deps/OBS.app/Contents/Frameworks')
    with (OUT / 'app.log').open('w') as log:
        app = subprocess.Popen([str(EXE)], cwd=ROOT, stdout=log, stderr=log)
    end = time.monotonic() + 30
    while not SOCKET.exists():
        assert app.poll() is None and time.monotonic() < end, 'Motive did not start'
        time.sleep(.1)
    # The socket opens before libobs has loaded; only startup may be retried.
    while True:
        p = subprocess.run([str(EXE), 'ctl', '{"op":"status"}'], capture_output=True, text=True)
        if p.returncode == 0:
            break
        assert app.poll() is None and time.monotonic() < end, p.stdout
    initial = json.loads(p.stdout)['state']
    assert initial['pid'] == app.pid and initial['output'] == 'idle', initial['pid']
    assert all(s['spec']['kind'] in ('pattern', 'overlay') for s in initial['project']['graph']['sources'])
    ctl('select_audio', id='tone')
    a = graph()['active_scene']
    b = ctl('create_scene', name='H23 B')['state']['project']['graph']['active_scene']
    for order, (name, color, box) in enumerate((('Fondo', 0xc81e3c, (0, 0, 960, 540)), ('Bloque', 0xf0dc28, (680, 330, 120, 120)))):
        before = {s['id'] for s in graph()['sources']}
        ctl('create_overlay', scene_id=b, name=name, definition={
            'kind': 'shape', 'shape': 'rectangle', 'width': box[2], 'height': box[3], 'color': color,
            'opacity': 1.0, 'border_color': None, 'border_width': 0})
        g = graph()
        source = next(s['id'] for s in g['sources'] if s['id'] not in before)
        layer = next(l['id'] for s in g['scenes'] if s['id'] == b for l in s['layers'] if l['source_id'] == source)
        ctl('set_transform', scene_id=b, layer_id=layer, variant='horizontal',
            transform=dict(x=box[0], y=box[1], width=box[2], height=box[3], order=order, visible=True))
    wait(lambda s: not s['issues'])
    clip = OUT / 'h23-stinger.webm'
    stinger_clip(clip)
    asset = import_asset(clip)
    report['stinger_asset'] = asset

    record('cut', a, b, dict(kind='cut', duration_ms=0), check_cut)
    record('fade', a, b, dict(kind='fade', duration_ms=800), check_fade)
    record('slide', a, b, dict(kind='slide', duration_ms=800, direction='left'), check_slide)
    record('swipe', a, b, dict(kind='swipe', duration_ms=800, direction='up', swipe_in=False), check_swipe)
    record('fade_to_color', a, b, dict(kind='fade_to_color', duration_ms=1000, color=0x0040ff, switch_point=50), check_color)
    record('luma_wipe', a, b, dict(kind='luma_wipe', duration_ms=1000, image='iris', invert=False, softness=3), check_iris)
    record('stinger', a, b, dict(kind='stinger', asset_id=asset['id'], transition_point_ms=500), check_stinger)
    paths = {'cut': report['recordings']['cut']['path'], 'stinger': report['recordings']['stinger']['path'], 'clip': clip}

    def silent_stinger():
        levels = report['tone_3khz_max_db'] = {name: tone_level(path, 3000) for name, path in paths.items()}
        assert levels['clip'] > -30 and abs(levels['stinger'] - levels['cut']) < 6, levels
    analyses.append(('silent_stinger', silent_stinger))
    contracts(a, b, asset)
    if not args.skip_rtmp:
        rtmp(a, b, asset)
    configure(kind='cut', duration_ms=0)
    ctl('remove_asset', asset_id=asset['id'])
    report['final_stats'] = state()['stats']
    ctl('request_shutdown')
    app.wait(timeout=20)
    report['exit_code'] = app.returncode
    # Every analysis runs even if another fails, so one run reports them all.
    with ThreadPoolExecutor(3) as pool:
        jobs = [(name, pool.submit(work)) for name, work in analyses]
    failures = report['failures'] = {name: repr(job.exception())[:1500] for name, job in jobs if job.exception()}
    for name, _ in jobs:
        print('FAIL' if name in failures else 'pass', name, failures.get(name, ''), flush=True)
    assert not failures, 'see the report'
    report['ok'] = True
finally:
    if app and app.poll() is None:
        app.terminate()                 # Only the process started above.
        try:
            app.wait(timeout=20)
        except subprocess.TimeoutExpired:
            app.kill()
            app.wait()
        SOCKET.unlink(missing_ok=True)  # Created by that same process.
    if OUT.is_dir():
        (OUT / 'report.json').write_text(json.dumps(report, indent=1, ensure_ascii=False))
        print('ok' if report['ok'] else 'FAILED', OUT / 'report.json')
