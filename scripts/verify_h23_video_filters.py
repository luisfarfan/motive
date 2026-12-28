#!/usr/bin/env python3
"""H23: real libobs evidence for every video filter kind.

Starts one development owner from this checkout (data and socket under ./var),
drives it only through its control socket, and measures Program frames against
the unfiltered source. Content is generated here: a test card, a mask, a .cube
and a copy of one LUT shipped with the pinned OBS. No capture permission,
device, network or other Motive instance is used. Only the process started
here is stopped, by pid. Media stays in the ignored output directory.
"""
import argparse
import json
import math
import os
import pathlib
import shutil
import socket
import struct
import subprocess
import time
import zlib

ROOT = pathlib.Path(__file__).resolve().parents[1]
BINARY = ROOT / 'target/debug/motive'
DATA = ROOT / 'var'
SOCKET = DATA / 'run/motive.sock'
OBS = ROOT / '.deps/OBS.app/Contents'
W, H = 960, 540
BACKGROUND = (255, 0, 255)
BARS = [(255, 0, 0), (0, 255, 0), (0, 0, 255), (0, 255, 255), (255, 0, 255), (255, 255, 0), (255, 255, 255), (0, 0, 0)]


def png(path, width, height, pixel):
    raw = bytearray()
    for y in range(height):
        raw.append(0)
        for x in range(width):
            raw += bytes(pixel(x, y))
    def chunk(tag, data):
        return struct.pack('>I', len(data)) + tag + data + struct.pack('>I', zlib.crc32(tag + data))
    path.write_bytes(b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', width, height, 8, 2, 0, 0, 0))
                     + chunk(b'IDAT', zlib.compress(bytes(raw), 6)) + chunk(b'IEND', b''))
    os.chmod(path, 0o600)


def card(x, y):
    """Six 320x270 cells, each built for one family of filters."""
    column, row, cx, cy = x // 320, y // 270, x % 320, y % 270
    if (column, row) == (0, 0):   # green screen with a red subject
        return (220, 40, 40) if 100 <= cx < 220 and 75 <= cy < 195 else (0, 255, 0)
    if (column, row) == (1, 0):   # luminance ramp
        v = cx * 255 // 319
        return (v, v, v)
    if (column, row) == (2, 0):   # colour bars
        return BARS[cx // 40]
    if (column, row) == (0, 1):   # smooth fine texture: every pixel differs from its neighbours
        return (round(128 + 56 * math.sin(cx * .7) * math.sin(cy * .7)),) * 3
    if (column, row) == (1, 1):   # blue screen with a white subject
        return (255, 255, 255) if 120 <= cx < 200 and 95 <= cy < 175 else (0, 0, 255)
    return (0, 0, 0) if cx < 60 and cy < 60 else (255, 128, 0)   # asymmetric marker


class Owner:
    def __init__(self, out):
        self.out = out
        assert BINARY.is_file(), 'Build first: cargo build --locked'
        assert not SOCKET.exists(), f'{SOCKET} exists: another owner uses this checkout'
        # The OBS muxer plugin starts obs-ffmpeg-mux beside the executable, and
        # the helper resolves FFmpeg through ../Frameworks (as scripts/bundle.py).
        mux, frameworks = BINARY.parent / 'obs-ffmpeg-mux', BINARY.parent.parent / 'Frameworks'
        if not mux.exists():
            shutil.copy2(OBS / 'MacOS/obs-ffmpeg-mux', mux)
        if not frameworks.exists():
            frameworks.symlink_to(OBS / 'Frameworks', target_is_directory=True)
        env = {k: v for k, v in os.environ.items() if not k.startswith('DYLD_')}
        self.log = (out / 'owner.log').open('x')
        self.process = subprocess.Popen([str(BINARY)], cwd=ROOT, env=env, stdout=self.log, stderr=self.log)
        self.pid = self.process.pid
        self.started, self.timeouts = time.monotonic(), 0
        try:
            deadline = time.monotonic() + 90
            while True:   # the socket exists before the core answers its first command
                assert self.process.poll() is None, 'Owner exited at startup; see owner.log'
                assert time.monotonic() < deadline, 'Owner startup timeout'
                if SOCKET.exists():
                    try:
                        state = self.call('status', record=False)['state']
                        break
                    except (OSError, ValueError, AssertionError):
                        pass
                time.sleep(.25)
            assert state['pid'] == self.pid, 'Control socket belongs to another process'
        except BaseException:
            self.stop()
            raise

    # Reads that may be repeated when a loaded machine makes the core miss its
    # 5 s answer window. A mutation that times out is never repeated blindly.
    REPEATABLE = {'status', 'snapshot', 'video_filters', 'video_filter_capabilities', 'overlay_state'}

    def call(self, op, allow_error=False, record=True, **args):
        for attempt in range(6):
            value = self.once(op, record, args)
            if not (op in self.REPEATABLE and (value.get('error') or {}).get('code') == 'TIMEOUT'):
                break
            time.sleep(1)
        assert allow_error or value.get('ok') is True, f'{op} rejected: {value.get("error")}'
        return value

    def once(self, op, record, args):
        command = {'op': op, **args}
        started = time.monotonic()
        with socket.socket(socket.AF_UNIX) as channel:
            channel.settimeout(20)
            channel.connect(str(SOCKET))
            assert channel.getsockopt(0, 2) == self.pid, 'Connected peer is not the owner started here'
            channel.sendall((json.dumps({'command': command, 'origin': 'cli'}) + '\n').encode())
            try:
                with channel.makefile('rb') as response:
                    value = json.loads(response.readline(8 * 1024 * 1024))
            except TimeoutError:
                # No answer at all in 20 s: keep where every thread of the owner is, and the machine load.
                self.timeouts += 1
                (self.out / f'no-answer-{self.timeouts}-{op}.load.txt').write_text(f'load averages {os.getloadavg()}\n')
                subprocess.run(['/usr/bin/sample', str(self.pid), '2', '-file', str(self.out / f'no-answer-{self.timeouts}-{op}.sample.txt')],
                               capture_output=True, timeout=60)
                raise
        elapsed = round(time.monotonic() - started, 3)
        if (value.get('error') or {}).get('code') == 'TIMEOUT':
            # Keep what the owner was doing when it missed its answer window.
            self.timeouts += 1
            subprocess.run(['/usr/bin/sample', str(self.pid), '2', '-file', str(self.out / f'timeout-{self.timeouts}-{op}.sample.txt')],
                           capture_output=True, timeout=30)
        if record:
            with (self.out / 'operations.jsonl').open('a') as log:
                log.write(json.dumps({'at_s': round(started - self.started, 2), 'seconds': elapsed, 'request': command,
                                      'ok': value.get('ok'), 'error': value.get('error'), 'result': value.get('result')}) + '\n')
        return value

    def stop(self):
        if self.process.poll() is None:
            try:
                # A check that failed halfway may have left its recording
                # running, and the owner refuses to exit until it has ended.
                self.call('stop_output', allow_error=True, record=False)
                for _ in range(150):
                    state = self.call('status', record=False)['state']
                    if state['output'] in ('idle', 'error') and not state['output_lifecycle']['native_busy']:
                        break
                    time.sleep(.1)
                self.call('shutdown', allow_error=True)
                self.process.wait(20)
            except Exception:
                pass
        if self.process.poll() is None:
            self.process.terminate()   # only the pid started above
            try:
                self.process.wait(10)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait(10)
        self.log.close()
        return self.process.returncode


def rgb(path):
    data = subprocess.run(['ffmpeg', '-v', 'error', '-i', str(path), '-f', 'rawvideo', '-pix_fmt', 'rgb24', '-'],
                          check=True, capture_output=True).stdout
    assert len(data) == W * H * 3, f'{path}: unexpected frame size {len(data)}'
    return data


def at(frame, x, y):
    i = (y * W + x) * 3
    return tuple(frame[i:i + 3])


def near(a, b, tolerance=14):
    return all(abs(p - q) <= tolerance for p, q in zip(a, b))


def difference(a, b):
    """Mean absolute difference and share of pixels that moved visibly."""
    total = changed = 0
    for i in range(0, len(a), 3 * 7):   # every 7th pixel is ample for 518k pixels
        d = abs(a[i] - b[i]) + abs(a[i + 1] - b[i + 1]) + abs(a[i + 2] - b[i + 2])
        total += d
        changed += d > 24
    samples = len(range(0, len(a), 21))
    return round(total / samples / 3, 3), round(changed / samples, 4)


def cell_luma(frame, x0, y0, size=64):
    values = [sum(at(frame, x, y)) / 3 for y in range(y0, y0 + size) for x in range(x0, x0 + size)]
    mean = sum(values) / len(values)
    deviation = (sum((v - mean) ** 2 for v in values) / len(values)) ** .5
    return round(min(values), 1), round(max(values), 1), round(deviation, 2)


class Suite:
    def __init__(self, owner, out):
        self.owner, self.out, self.checks, self.frames = owner, out, [], {}

    def check(self, name, passed, **detail):
        self.checks.append({'name': name, 'status': 'PASS' if passed else 'FAIL', **detail})
        print(('PASS ' if passed else 'FAIL ') + name, json.dumps(detail))

    def snapshot(self, name, settle=.5):
        time.sleep(settle)
        self.owner.call('snapshot')
        target = self.out / f'{name}.png'
        shutil.copy2(DATA / 'evidence/preview.png', target)
        self.frames[name] = rgb(target)
        return self.frames[name]

    def runtime(self, source):
        return self.owner.call('video_filters', source_id=source)['result']

    def add(self, source, kind, settings=None, enabled=True):
        result = self.owner.call('add_video_filter', source_id=source, kind=kind)['result']
        filter_id = result['filter_id']
        if settings is not None:
            self.owner.call('update_video_filter', source_id=source, filter_id=filter_id, settings={'kind': kind, **settings})
        if not enabled:
            self.owner.call('set_video_filter_enabled', source_id=source, filter_id=filter_id, enabled=False)
        return filter_id

    def clear(self, source):
        for item in self.runtime(source)['filters']:
            self.owner.call('remove_video_filter', source_id=source, filter_id=item['id'])

    def filtered(self, name, source, kind, settings, expect, before=(), **extra):
        """One filter on the card (after an optional prefix chain): frame, runtime, verdict, then removed.

        The first filter of a type compiles its effect on the graphics thread,
        so the frame is sampled again for a few seconds before it is judged.
        """
        self.clear(source)
        for other, values in before:
            self.add(source, other, values)
        self.add(source, kind, settings)
        started = time.monotonic()
        for attempt in range(8):
            frame = self.snapshot(name)
            runtime = self.runtime(source)['runtime']
            verdict, detail = expect(frame, runtime)
            if verdict:
                break
        mean, changed = difference(self.frames['baseline'], frame)
        native = runtime['filters'][-1]
        self.check(name, verdict and all(f['attached'] and f['enabled'] for f in runtime['filters']),
                   kind=kind, native_type=native['type'], mean_abs_diff=mean, changed_share=changed,
                   source_size=[runtime['width'], runtime['height']], visible_after_s=round(time.monotonic() - started, 1),
                   **detail, **extra)
        self.clear(source)


def import_asset(owner, name):
    owner.call('import_asset', file_name=name)
    for _ in range(300):
        job = owner.call('overlay_state')['result']['import']
        if job['phase'] != 'running':
            assert job['phase'] == 'completed', f'import {name}: {job}'
            return job['asset']
        time.sleep(.1)
    raise AssertionError('import timeout')


def layer_of(state, scene, source):
    scene = next(s for s in state['project']['graph']['scenes'] if s['id'] == scene)
    return next(l['id'] for l in scene['layers'] if l['source_id'] == source)


def main():
    global BINARY
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', required=True, type=pathlib.Path)
    parser.add_argument('--only', choices=['all', 'live'], default='all',
                        help='live: only the edits made while a recording runs')
    parser.add_argument('--binary', type=pathlib.Path, default=BINARY, help='owner executable inside target/debug')
    parser.add_argument('--rapid', type=int, default=20, help='quick add-and-remove rounds of crop and of scale while recording')
    parser.add_argument('--pause', type=float, default=.1, help='seconds between the commands of a quick round')
    args = parser.parse_args()
    out = args.output.absolute()
    out.mkdir(parents=True, exist_ok=False)
    BINARY = args.binary.resolve()
    assert BINARY.parent == ROOT / 'target/debug', 'The owner must run from this checkout'
    owner = Owner(out)
    report = {'status': 'FAIL', 'owner_pid': owner.pid, 'binary': str(BINARY), 'load_averages_at_start': os.getloadavg(),
              'commit': subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()}
    suite = Suite(owner, out)
    try:
        if args.only == 'all':
            run(owner, suite, out, report)
        live_every_kind(owner, suite, out, report, args.rapid, args.pause)
        report['status'] = 'PASS' if suite.checks and all(c['status'] == 'PASS' for c in suite.checks) else 'FAIL'
    except Exception as error:   # keep the partial evidence and the reason
        report['error'] = repr(error)
    finally:
        report['load_averages_at_end'] = os.getloadavg()
        report['owner_exit'] = owner.stop()
        report['socket_removed'] = not SOCKET.exists()
        report['checks'] = suite.checks
        (out / 'report.json').write_text(json.dumps(report, indent=2) + '\n')
    print(json.dumps({'status': report['status'], 'checks': len(suite.checks),
                      'failed': [c['name'] for c in suite.checks if c['status'] != 'PASS'],
                      'error': report.get('error'), 'output': str(out)}))
    return int(report['status'] != 'PASS')


def run(owner, suite, out, report):
    check = suite.check
    capabilities = owner.call('video_filter_capabilities')['result']
    report['capabilities'] = {k['kind']: k['available'] for k in capabilities['kinds']}
    check('all twelve kinds are registered in libobs', capabilities['module_loaded'] and all(report['capabilities'].values()),
          kinds=report['capabilities'])

    # Controlled content, through the same private inbox as any import.
    inbox = DATA / 'imports'
    png(inbox / 'h23-card.png', W, H, card)
    png(inbox / 'h23-mask.png', W, H, lambda x, y: (255, 255, 255) if x < W // 2 else (0, 0, 0))
    shutil.copyfile(OBS / 'PlugIns/obs-filters.plugin/Contents/Resources/LUTs/invert.png', inbox / 'h23-invert-lut.png')
    with (inbox / 'h23-swap.cube').open('w') as cube:   # red and blue exchanged
        cube.write('TITLE "h23 swap"\nLUT_3D_SIZE 17\n')
        for b in range(17):
            for g in range(17):
                for r in range(17):
                    cube.write(f'{b / 16:.6f} {g / 16:.6f} {r / 16:.6f}\n')
    for name in ['h23-invert-lut.png', 'h23-swap.cube']:
        os.chmod(inbox / name, 0o600)
    assets = {name: import_asset(owner, f'h23-{name}') for name in ['card.png', 'mask.png', 'invert-lut.png', 'swap.cube']}
    check('.cube and PNG LUT enter the asset store with typed metadata',
          assets['swap.cube']['kind'] == 'lut' and (assets['swap.cube']['width'], assets['swap.cube']['height']) == (17, 3)
          and assets['invert-lut.png']['kind'] == 'image' and assets['invert-lut.png']['width'] == 512,
          cube=assets['swap.cube'], png=assets['invert-lut.png'])

    scene = owner.call('create_scene', name='H23 filtros')['state']['project']['graph']['active_scene']
    full = {'x': 0, 'y': 0, 'width': W, 'height': H, 'visible': True}
    backdrop = owner.call('create_overlay', scene_id=scene, name='Fondo', definition={
        'kind': 'shape', 'shape': 'rectangle', 'width': W, 'height': H, 'color': 0xff00ff, 'opacity': 1,
        'border_color': None, 'border_width': 0})
    owner.call('set_transform', scene_id=scene, layer_id=layer_of(backdrop['state'], scene, backdrop['result']['source_id']),
               variant='horizontal', transform={**full, 'order': 0})
    image = owner.call('create_overlay', scene_id=scene, name='Carta', definition={
        'kind': 'image', 'asset_id': assets['card.png']['id'], 'opacity': 1})
    src = image['result']['source_id']
    owner.call('set_transform', scene_id=scene, layer_id=layer_of(image['state'], scene, src),
               variant='horizontal', transform={**full, 'order': 1})

    baseline = suite.snapshot('baseline', settle=1.5)
    again = suite.snapshot('baseline-repeat')
    probes = {'green': (40, 40), 'subject': (160, 135), 'ramp_dark': (360, 135), 'ramp_bright': (600, 135),
              'bar_red': (660, 135), 'bar_white': (900, 135), 'blue': (360, 310), 'blue_subject': (480, 405),
              'orange': (860, 430), 'marker': (670, 300)}
    report['baseline_probes'] = {name: at(baseline, *point) for name, point in probes.items()}
    check('unfiltered card renders 1:1 and is static',
          near(at(baseline, *probes['green']), (0, 255, 0)) and near(at(baseline, *probes['subject']), (220, 40, 40), 20)
          and near(at(baseline, *probes['bar_red']), (255, 0, 0)) and near(at(baseline, *probes['blue']), (0, 0, 255))
          and near(at(baseline, *probes['orange']), (255, 128, 0)) and difference(baseline, again)[0] < .2,
          probes=report['baseline_probes'], repeat_mean_abs_diff=difference(baseline, again)[0])
    p = lambda frame, name: at(frame, *probes[name])
    kept = lambda frame, name: near(p(frame, name), p(baseline, name))
    cleared = lambda frame, name: near(p(frame, name), BACKGROUND, 20)
    gray = lambda c: max(c) - min(c) <= 16

    key = {'opacity': 1.0, 'contrast': 0.0, 'brightness': 0.0, 'gamma': 0.0}
    suite.filtered('chroma_key', src, 'chroma_key', {'key': 'green', 'key_color': 0x00ff00, 'similarity': 400, 'smoothness': 80, 'spill': 100, **key},
                   lambda f, r: (cleared(f, 'green') and kept(f, 'subject') and kept(f, 'blue') and kept(f, 'orange'),
                                 {'green': p(f, 'green'), 'subject': p(f, 'subject'), 'blue': p(f, 'blue')}))
    suite.filtered('color_key', src, 'color_key', {'key': 'blue', 'key_color': 0x0000ff, 'similarity': 80, 'smoothness': 50, **key},
                   lambda f, r: (cleared(f, 'blue') and kept(f, 'blue_subject') and kept(f, 'green') and kept(f, 'orange'),
                                 {'blue': p(f, 'blue'), 'blue_subject': p(f, 'blue_subject'), 'green': p(f, 'green')}))
    suite.filtered('color_key_custom', src, 'color_key', {'key': 'custom', 'key_color': 0xff8000, 'similarity': 80, 'smoothness': 50, **key},
                   lambda f, r: (cleared(f, 'orange') and kept(f, 'blue') and kept(f, 'green'),
                                 {'orange': p(f, 'orange'), 'blue': p(f, 'blue')}))
    suite.filtered('luma_key', src, 'luma_key', {'luma_max': 1.0, 'luma_min': 0.5, 'luma_max_smooth': 0.0, 'luma_min_smooth': 0.0},
                   lambda f, r: (cleared(f, 'ramp_dark') and kept(f, 'ramp_bright') and kept(f, 'bar_white'),
                                 {'ramp_dark': p(f, 'ramp_dark'), 'ramp_bright': p(f, 'ramp_bright')}))

    crop = {'relative': True, 'left': 0, 'top': 0, 'right': 0, 'bottom': 0, 'width': 0, 'height': 0}
    suite.filtered('crop_relative', src, 'crop', {**crop, 'left': 320, 'top': 270},
                   lambda f, r: ((r['width'], r['height']) == (640, 270) and not kept(f, 'green'), {'green_probe': p(f, 'green')}))
    suite.filtered('crop_absolute', src, 'crop', {**crop, 'relative': False, 'width': 320, 'height': 270},
                   lambda f, r: ((r['width'], r['height']) == (320, 270) and near(at(f, 480, 270), (220, 40, 40), 20),
                                 {'centre': at(f, 480, 270)}))
    suite.filtered('crop_pad', src, 'crop', {**crop, 'left': -160, 'right': -160},
                   lambda f, r: ((r['width'], r['height']) == (1280, 540) and near(at(f, 20, 270), BACKGROUND, 20),
                                 {'left_edge': at(f, 20, 270)}))

    correction = {'gamma': 0.0, 'contrast': 0.0, 'brightness': 0.0, 'saturation': 0.0, 'hue_shift': 0.0,
                  'opacity': 1.0, 'color_multiply': 0xffffff, 'color_add': 0}
    suite.filtered('color_correction_saturation', src, 'color_correction', {**correction, 'saturation': -1.0},
                   lambda f, r: (gray(p(f, 'bar_red')) and gray(p(f, 'green')) and gray(p(f, 'orange')) and kept(f, 'bar_white'),
                                 {'bar_red': p(f, 'bar_red'), 'green': p(f, 'green'), 'orange': p(f, 'orange')}))
    suite.filtered('color_correction_hue', src, 'color_correction', {**correction, 'hue_shift': 180.0},
                   lambda f, r: (p(f, 'bar_red')[0] < 90 and p(f, 'bar_red')[2] > 150 and kept(f, 'bar_white'),
                                 {'bar_red': p(f, 'bar_red')}))
    suite.filtered('color_correction_multiply', src, 'color_correction', {**correction, 'color_multiply': 0xff0000},
                   lambda f, r: (near(p(f, 'bar_white'), (255, 0, 0), 20) and near(p(f, 'blue'), (0, 0, 0), 20),
                                 {'bar_white': p(f, 'bar_white'), 'blue': p(f, 'blue')}))
    suite.filtered('color_correction_opacity', src, 'color_correction', {**correction, 'opacity': 0.5},
                   # libobs blends in linear light: half green over half magenta is sRGB 188 grey.
                   lambda f, r: (near(p(f, 'green'), (188, 188, 188), 12), {'green_over_magenta': p(f, 'green')}))

    lut = {'amount': 1.0, 'passthrough_alpha': False}
    # Every LUT shipped with the pinned module, each judged on what it is meant to do.
    red, orange, white = (lambda f: p(f, 'bar_red')), (lambda f: p(f, 'orange')), (lambda f: p(f, 'bar_white'))
    bundled = {
        'original': lambda f: all(kept(f, name) for name in probes),
        'grayscale': lambda f: gray(red(f)) and gray(orange(f)) and kept(f, 'bar_white'),
        'black_and_white': lambda f: all(gray(p(f, name)) for name in probes) and not kept(f, 'bar_red'),
        'invert': lambda f: near(white(f), (0, 0, 0), 20) and near(red(f), (0, 255, 255), 20),
        'posterize': lambda f: kept(f, 'bar_red') and not kept(f, 'ramp_bright'),
        'red_isolated': lambda f: kept(f, 'bar_red') and gray(p(f, 'green')) and gray(p(f, 'blue')),
        'teal_lows_orange_highs': lambda f: not kept(f, 'bar_red') and not gray(p(f, 'ramp_dark')),
    }
    for name, verdict in bundled.items():
        suite.filtered(f'lut_bundled_{name}', src, 'lut', {'lut': {'source': 'bundled', 'name': name}, **lut},
                       lambda f, r, verdict=verdict: (verdict(f), {k: p(f, k) for k in ('bar_red', 'green', 'orange', 'ramp_dark', 'ramp_bright')}))
    suite.filtered('lut_asset_png_invert', src, 'lut', {'lut': {'source': 'asset', 'asset_id': assets['invert-lut.png']['id']}, **lut},
                   lambda f, r: (near(p(f, 'bar_white'), (0, 0, 0), 20) and near(p(f, 'bar_red'), (0, 255, 255), 20),
                                 {'bar_white': p(f, 'bar_white'), 'bar_red': p(f, 'bar_red')}))
    suite.filtered('lut_asset_cube_swap', src, 'lut', {'lut': {'source': 'asset', 'asset_id': assets['swap.cube']['id']}, **lut},
                   lambda f, r: (near(p(f, 'bar_red'), (0, 0, 255), 20) and near(p(f, 'blue'), (255, 0, 0), 20) and kept(f, 'green'),
                                 {'bar_red': p(f, 'bar_red'), 'blue': p(f, 'blue')}))
    suite.filtered('lut_amount_half', src, 'lut', {'lut': {'source': 'asset', 'asset_id': assets['swap.cube']['id']}, 'amount': 0.5, 'passthrough_alpha': False},
                   lambda f, r: (60 < p(f, 'bar_red')[0] < 220 and 60 < p(f, 'bar_red')[2] < 220, {'bar_red': p(f, 'bar_red')}))

    mask = {'asset_id': assets['mask.png']['id'], 'color': 0xffffff, 'opacity': 1.0, 'stretch': False}
    suite.filtered('image_mask_alpha', src, 'image_mask', {'mode': 'alpha_mask_color', **mask},
                   lambda f, r: (kept(f, 'green') and cleared(f, 'orange') and cleared(f, 'bar_white'),
                                 {'left': p(f, 'green'), 'right': p(f, 'orange')}))
    suite.filtered('image_mask_blend_multiply', src, 'image_mask', {'mode': 'blend_multiply', **mask},
                   lambda f, r: (kept(f, 'green') and near(p(f, 'orange'), (0, 0, 0), 20), {'left': p(f, 'green'), 'right': p(f, 'orange')}))
    suite.filtered('image_mask_blend_add', src, 'image_mask', {'mode': 'blend_add', **mask},
                   lambda f, r: (near(p(f, 'green'), (255, 255, 255), 20) and kept(f, 'orange'), {'left': p(f, 'green'), 'right': p(f, 'orange')}))
    suite.filtered('image_mask_blend_subtract', src, 'image_mask', {'mode': 'blend_subtract', **mask},
                   lambda f, r: (near(p(f, 'green'), (0, 0, 0), 20) and kept(f, 'orange'), {'left': p(f, 'green'), 'right': p(f, 'orange')}))

    detail = cell_luma(baseline, 40, 310)
    suite.filtered('sharpen', src, 'sharpen', {'sharpness': 1.0},
                   lambda f, r: (cell_luma(f, 40, 310)[0] < detail[0] - 8 and cell_luma(f, 40, 310)[1] > detail[1] + 8,
                                 {'detail_min_max_dev': cell_luma(f, 40, 310), 'baseline_min_max_dev': detail}))
    suite.filtered('blur', src, 'blur', {'radius': 16.0},
                   lambda f, r: (cell_luma(f, 40, 310)[2] < detail[2] / 6 and kept(f, 'orange')
                                 and (r['width'], r['height']) == (W, H),
                                 {'detail_min_max_dev': cell_luma(f, 40, 310), 'baseline_min_max_dev': detail}))
    suite.filtered('blur_small', src, 'blur', {'radius': 3.0},
                   lambda f, r: (detail[2] / 6 < cell_luma(f, 40, 310)[2] < detail[2] * .8,
                                 {'detail_min_max_dev': cell_luma(f, 40, 310), 'baseline_min_max_dev': detail}))

    # As in OBS, a scale filter declares a new size and sampling for what follows
    # it; Motive's layer then fits that size inside its box. So a changed aspect
    # is letterboxed, and a later filter works at the declared resolution.
    scale = {'sampling': 'point', 'undistort': False}
    suite.filtered('scale_size', src, 'scale', {'target': {'mode': 'size', 'width': 480, 'height': 540}, **scale},
                   lambda f, r: ((r['width'], r['height']) == (480, 540) and near(at(f, 100, 270), BACKGROUND, 20)
                                 and near(at(f, 260, 40), (0, 255, 0), 20) and near(at(f, 700, 420), (255, 128, 0), 20),
                                 {'pillar': at(f, 100, 270), 'left_content': at(f, 260, 40), 'right_content': at(f, 700, 420)}))
    neutral = dict(correction)
    suite.filtered('scale_resample', src, 'color_correction', neutral,
                   lambda f, r: ((r['width'], r['height']) == (96, 54) and kept(f, 'orange') and kept(f, 'green')
                                 and abs(cell_luma(f, 40, 310)[2] - detail[2]) > 4,
                                 {'detail_min_max_dev': cell_luma(f, 40, 310), 'baseline_min_max_dev': detail}),
                   before=[('scale', {'target': {'mode': 'size', 'width': 96, 'height': 54}, **scale})])
    suite.filtered('scale_aspect', src, 'scale', {'target': {'mode': 'aspect_ratio', 'width': 1, 'height': 1}, 'sampling': 'bicubic', 'undistort': False},
                   lambda f, r: (r['width'] == r['height'] and r['width'] > 0 and near(at(f, 100, 270), BACKGROUND, 20),
                                 {'pillar': at(f, 100, 270)}))
    suite.filtered('scale_canvas', src, 'scale', {'target': {'mode': 'canvas'}, 'sampling': 'bicubic', 'undistort': False},
                   lambda f, r: ((r['width'], r['height']) == (W, H) and kept(f, 'orange'), {}))

    # Scroll is time-dependent: two instants differ from the source and from each other.
    suite.clear(src)
    scroll = suite.add(src, 'scroll', {'speed_x': 120.0, 'speed_y': 0.0, 'limit_width': None, 'limit_height': None, 'looping': True})
    first = suite.snapshot('scroll_t0', settle=.6)
    second = suite.snapshot('scroll_t1', settle=.8)
    owner.call('update_video_filter', source_id=src, filter_id=scroll, settings={
        'kind': 'scroll', 'speed_x': 0.0, 'speed_y': 0.0, 'limit_width': None, 'limit_height': None, 'looping': True})
    stopped = suite.snapshot('scroll_stopped')
    check('scroll', difference(baseline, first)[1] > .1 and difference(first, second)[1] > .1 and difference(baseline, stopped)[0] < .5,
          kind='scroll', moving_vs_source=difference(baseline, first), instant_vs_instant=difference(first, second),
          stopped_vs_source=difference(baseline, stopped))
    owner.call('update_video_filter', source_id=src, filter_id=scroll, settings={
        'kind': 'scroll', 'speed_x': 0.0, 'speed_y': 0.0, 'limit_width': 320, 'limit_height': 270, 'looping': False})
    time.sleep(.4)
    limited = suite.runtime(src)['runtime']
    check('scroll_limit', (limited['width'], limited['height']) == (320, 270), source_size=[limited['width'], limited['height']])

    # Chain semantics: order, enable, stable ids, rejected edits.
    suite.clear(src)
    crop_id = suite.add(src, 'crop', {**crop, 'left': 160})
    scale_id = suite.add(src, 'scale', {'target': {'mode': 'size', 'width': 320, 'height': 270}, **scale})
    time.sleep(.4)
    crop_first = suite.runtime(src)
    owner.call('move_video_filter', source_id=src, filter_id=scale_id, index=0)
    time.sleep(.4)
    scale_first = suite.runtime(src)
    size = lambda r: (r['runtime']['width'], r['runtime']['height'])
    ids = lambda r: [f['id'] for f in r['filters']]
    native_ids = lambda r: [f['id'] for f in r['runtime']['filters']]
    check('order changes the result', size(crop_first) == (320, 270) and size(scale_first) == (160, 270)
          and ids(crop_first) == [crop_id, scale_id] == native_ids(crop_first)
          and ids(scale_first) == [scale_id, crop_id] == native_ids(scale_first),
          crop_then_scale=size(crop_first), scale_then_crop=size(scale_first),
          native_index=[[f['id'], f['native_index']] for f in scale_first['runtime']['filters']])
    owner.call('set_video_filter_enabled', source_id=src, filter_id=crop_id, enabled=False)
    owner.call('set_video_filter_enabled', source_id=src, filter_id=scale_id, enabled=False)
    disabled = suite.snapshot('chain_disabled')
    state = suite.runtime(src)
    check('disabled filters keep their place and stop affecting the frame',
          difference(baseline, disabled)[0] < .5 and size(state) == (W, H) and ids(state) == [scale_id, crop_id]
          and [f['enabled'] for f in state['runtime']['filters']] == [False, False],
          mean_abs_diff=difference(baseline, disabled)[0])
    rejected = {
        'unknown kind': owner.call('add_video_filter', allow_error=True, source_id=src, kind='noise_suppress_filter_v2'),
        'raw settings': owner.call('update_video_filter', allow_error=True, source_id=src, filter_id=crop_id, settings={'left': 4}),
        'out of range': owner.call('update_video_filter', allow_error=True, source_id=src, filter_id=crop_id, settings={**crop, 'kind': 'crop', 'left': 99999}),
        'kind change': owner.call('update_video_filter', allow_error=True, source_id=src, filter_id=crop_id, settings={'kind': 'sharpen', 'sharpness': .5}),
        'foreign asset': owner.call('update_video_filter', allow_error=True, source_id=src, filter_id=crop_id, settings={
            'kind': 'lut', 'lut': {'source': 'asset', 'asset_id': '/etc/hosts'}, 'amount': 1.0, 'passthrough_alpha': False}),
        'missing filter': owner.call('remove_video_filter', allow_error=True, source_id=src, filter_id='filter-999999'),
        'missing source': owner.call('add_video_filter', allow_error=True, source_id='nope', kind='blur'),
        'bad index': owner.call('move_video_filter', allow_error=True, source_id=src, filter_id=crop_id, index=7),
    }
    after = suite.runtime(src)
    check('invalid commands are rejected without touching the chain',
          all(r.get('ok') is False for r in rejected.values()) and ids(after) == ids(state) and native_ids(after) == native_ids(state),
          codes={name: r.get('error', {}).get('code') for name, r in rejected.items()})
    suite.clear(src)
    suite.add(src, 'image_mask', {'mode': 'alpha_mask_color', **mask})
    refused = owner.call('remove_asset', allow_error=True, asset_id=assets['mask.png']['id'])
    check('an asset used by a filter cannot be removed', refused.get('ok') is False and refused['error']['code'] == 'ASSET_IN_USE',
          code=refused.get('error', {}).get('code'))

    # Persistence: v7 on disk, older shape when the chain is empty, restore rebuilds libobs filters.
    suite.clear(src)
    saved_chain = [suite.add(src, 'chroma_key'), suite.add(src, 'lut', {'lut': {'source': 'asset', 'asset_id': assets['swap.cube']['id']}, **lut}),
                   suite.add(src, 'blur', {'radius': 6.0}, enabled=False)]
    expected = suite.snapshot('persisted_chain')
    version = owner.call('save_project')['state']['project']['version']
    stored = json.loads((DATA / 'project.json').read_text())
    stored_chain = next(s for s in stored['graph']['sources'] if s['id'] == src)['filters']
    suite.clear(src)
    emptied = suite.snapshot('persisted_cleared')
    cleared_version = owner.call('status')['state']['project']['version']
    owner.call('load_project')
    restored = suite.snapshot('persisted_restored', settle=1.0)
    loaded = suite.runtime(src)
    check('project v7 saves and restores the chain',
          version == 7 and stored['version'] == 7 and [f['id'] for f in stored_chain] == saved_chain
          and cleared_version < 7 and difference(baseline, emptied)[0] < .5
          and ids(loaded) == saved_chain and native_ids(loaded) == saved_chain
          and [f['enabled'] for f in loaded['filters']] == [True, True, False]
          and all(f['attached'] for f in loaded['runtime']['filters']) and difference(expected, restored)[0] < .5,
          saved_version=version, version_without_filters=cleared_version, restored_vs_saved=difference(expected, restored)[0],
          filtered_vs_source=difference(baseline, expected))

    # A full scene sync (another source added and placed) must keep the chain attached.
    other = owner.call('create_overlay', scene_id=scene, name='Otra', definition={
        'kind': 'shape', 'shape': 'rectangle', 'width': 40, 'height': 40, 'color': 0xffffff, 'opacity': 1,
        'border_color': None, 'border_width': 0})
    owner.call('set_transform', scene_id=scene, layer_id=layer_of(other['state'], scene, other['result']['source_id']),
               variant='horizontal', transform={'x': 910, 'y': 495, 'width': 40, 'height': 40, 'visible': True, 'order': 3})
    synced = suite.snapshot('chain_after_scene_sync')
    after_sync = suite.runtime(src)
    check('a full scene sync keeps the chain attached',
          native_ids(after_sync) == saved_chain and all(f['attached'] for f in after_sync['runtime']['filters'])
          and all(near(p(synced, name), p(expected, name), 6) for name in probes) and near(at(synced, 930, 515), (255, 255, 255)),
          native_ids=native_ids(after_sync), new_source_pixel=at(synced, 930, 515))
    suite.clear(src)

    # An imported video is an asynchronous libobs source, like a camera: the
    # same effect filters must run on it.
    clip = out / 'h23-clip.mp4'
    subprocess.run(['ffmpeg', '-nostdin', '-v', 'error', '-f', 'lavfi', '-i', 'color=c=0x20c040:size=320x180:rate=30',
                    '-t', '3', '-c:v', 'libx264', '-pix_fmt', 'yuv420p', '-movflags', '+faststart', str(clip)], check=True)
    shutil.copyfile(clip, inbox / clip.name)
    os.chmod(inbox / clip.name, 0o600)
    video_asset = import_asset(owner, clip.name)
    video = owner.call('create_overlay', scene_id=scene, name='Clip', definition={
        'kind': 'video', 'asset_id': video_asset['id'], 'opacity': 1, 'looping': True})
    vid = video['result']['source_id']
    owner.call('set_transform', scene_id=scene, layer_id=layer_of(video['state'], scene, vid),
               variant='horizontal', transform={**full, 'order': 4})
    for _ in range(12):   # decoding starts asynchronously
        plain = suite.snapshot('video_plain')
        if at(plain, 480, 270)[1] > 150:
            break
    suite.add(vid, 'color_correction', {**correction, 'saturation': -1.0})
    suite.add(vid, 'crop', {**crop, 'left': 160})
    for _ in range(8):
        graded = suite.snapshot('video_filtered')
        if gray(at(graded, 600, 270)):
            break
    video_runtime = suite.runtime(vid)['runtime']
    check('filters run on an imported video (asynchronous source)',
          video_asset['kind'] == 'video' and at(plain, 480, 270)[1] > 150 and not gray(at(plain, 480, 270))
          and gray(at(graded, 600, 270)) and (video_runtime['width'], video_runtime['height']) == (160, 180)
          and all(f['attached'] for f in video_runtime['filters']) and video_runtime['native_filter_count'] == 2,
          plain=at(plain, 480, 270), filtered=at(graded, 600, 270), source_size=[video_runtime['width'], video_runtime['height']],
          base_size=[video_runtime['base_width'], video_runtime['base_height']], frame_monitor=video_runtime['frame_monitor'])
    suite.clear(vid)

    live_recording(owner, suite, out, report)


def live_recording(owner, suite, out, report):
    """Filters edited while a real recording runs, on the built-in pattern."""
    check = suite.check
    first_scene = owner.call('status')['state']['project']['graph']['scenes'][0]['id']
    owner.call('select_scene', scene_id=first_scene)
    time.sleep(1.0)
    before = owner.call('status')['state']
    path = pathlib.Path(owner.call('start_recording')['state']['output_path'])
    assert DATA in path.parents, f'recording outside this checkout: {path}'
    marks = {'start': time.monotonic()}
    time.sleep(2.0)
    delay = suite.add('main', 'render_delay', {'delay_ms': 500})
    marks['delay'] = time.monotonic()
    time.sleep(2.5)
    hue = suite.add('main', 'color_correction', {'gamma': 0.0, 'contrast': 0.0, 'brightness': 0.0, 'saturation': 0.0,
                                                 'hue_shift': 120.0, 'opacity': 1.0, 'color_multiply': 0xffffff, 'color_add': 0})
    marks['hue'] = time.monotonic()
    time.sleep(1.5)
    during = owner.call('status')['state']
    owner.call('stop_output')
    for _ in range(400):
        state = owner.call('status')['state']
        if state['output'] in ('idle', 'error') and not state['output_lifecycle']['native_busy']:
            break
        time.sleep(.1)
    assert state['output'] == 'idle' and path.is_file(), f'no recording produced: {state["output"]} {state["output_failure"]}'
    media = out / 'live-edit.mkv'
    shutil.copy2(path, media)
    probe = json.loads(subprocess.run(['ffprobe', '-v', 'error', '-count_frames', '-select_streams', 'v:0', '-show_entries',
                                       'stream=codec_name,width,height,nb_read_frames,avg_frame_rate', '-of', 'json', str(media)],
                                      check=True, capture_output=True, text=True).stdout)['streams'][0]
    frames = int(probe['nb_read_frames'])
    # One row through the moving square and one through the top colour blocks.
    rows = subprocess.run(['ffmpeg', '-v', 'error', '-i', str(media), '-vf', 'format=rgb24,crop=960:1:0:270', '-f', 'rawvideo', '-pix_fmt', 'rgb24', '-'],
                          check=True, capture_output=True).stdout
    tops = subprocess.run(['ffmpeg', '-v', 'error', '-i', str(media), '-vf', 'format=rgb24,crop=1:1:160:75', '-f', 'rawvideo', '-pix_fmt', 'rgb24', '-'],
                          check=True, capture_output=True).stdout
    assert len(rows) == frames * W * 3 and len(tops) == frames * 3
    positions = []
    for n in range(frames):
        row = rows[n * W * 3:(n + 1) * W * 3]
        bright = [x for x in range(W) if row[x * 3] > 180 and row[x * 3 + 1] > 180 and row[x * 3 + 2] > 180]
        positions.append(bright[0] if bright and len(bright) <= 90 else None)   # a wrapped square is skipped
    fps = 30
    # The square advances 110 px/s on an 800 px track. Its phase (position
    # minus what the frame index predicts) is constant until the delay starts.
    phases = [None if x is None else (x - 40 - n * 110 / fps) % 800 for n, x in enumerate(positions)]
    def median(values):
        values = sorted(v for v in values if v is not None)
        return values[len(values) // 2] if values else None
    delay_frame = int((marks['delay'] - marks['start']) * fps)
    hue_frame = int((marks['hue'] - marks['start']) * fps)
    early = median(phases[10:max(11, delay_frame - 15)])
    late = median(phases[delay_frame + 30:max(delay_frame + 31, hue_frame - 5)])
    lag = None if early is None or late is None else round(((early - late + 400) % 800) - 400, 1)
    top = lambda n: tuple(tops[n * 3:n * 3 + 3])
    colour_before, colour_after = top(max(0, hue_frame - 20)), top(frames - 5)
    for name, frame in [('live-before', 20), ('live-delayed', min(frames - 1, delay_frame + 45)), ('live-hue', frames - 5)]:
        subprocess.run(['ffmpeg', '-v', 'error', '-y', '-i', str(media), '-vf', f'select=eq(n\\,{frame})', '-frames:v', '1', str(out / f'{name}.png')], check=True)
    report['live_recording'] = {'file': media.name, 'bytes': media.stat().st_size, 'stream': probe, 'delay_frame': delay_frame,
                                'hue_frame': hue_frame, 'phase_before_px': early, 'phase_delayed_px': late}
    check('render_delay holds the picture back while recording', lag is not None and 40 <= lag <= 70,
          kind='render_delay', measured_lag_px=lag, expected_lag_px=55.0, delay_ms=500, frames=frames)
    check('colour correction added mid-recording changes later frames only',
          near(colour_before, (33, 156, 135), 30) and not near(colour_after, colour_before, 40),
          teal_block_before=colour_before, teal_block_after=colour_after)
    check('recording stayed one continuous stream during filter edits',
          probe['codec_name'] == 'h264' and (int(probe['width']), int(probe['height'])) == (W, H) and frames >= 150
          and during['output'] == 'recording' and before['project']['version'] < 7 and during['project']['version'] == 7,
          frames=frames, output_during=during['output'])
    for filter_id in (hue, delay):
        owner.call('remove_video_filter', source_id='main', filter_id=filter_id)


# Settings that change the size the source reports, the case that used to end a recording.
SIZED = {'crop': {'relative': True, 'left': 320, 'top': 0, 'right': 0, 'bottom': 0, 'width': 0, 'height': 0},
         'scale': {'target': {'mode': 'size', 'width': 480, 'height': 540}, 'sampling': 'bicubic', 'undistort': False}}


def row_deviation(row, reference):
    """Pixels of one row that differ visibly from a reference row."""
    return sum(1 for i in range(0, len(row), 3)
               if abs(row[i] - reference[i]) > 48 or abs(row[i + 1] - reference[i + 1]) > 48 or abs(row[i + 2] - reference[i + 2]) > 48)


def live_every_kind(owner, suite, out, report, rounds=20, pause=.1):
    """Every kind added, disabled, enabled and removed while a real recording runs.

    The recording must go on after each command, end as one stream, and during
    the crop and scale edits every frame must show the layer whole: either as
    it was before the edit or as it is after it.
    """
    check, fps = suite.check, 30
    suite.clear('main')
    kinds = [k['kind'] for k in owner.call('video_filter_capabilities')['result']['kinds'] if k['available']]
    live_commits = lambda: (owner.call('status', record=False)['state']['video_filters'].get('runtime') or {}).get('live_commits') or {}
    counted = live_commits()
    path = pathlib.Path(owner.call('start_recording')['state']['output_path'])
    assert DATA in path.parents, f'recording outside this checkout: {path}'
    started, steps, marks = time.monotonic(), [], {}

    def step(phase, label, op, **args):
        answer = owner.call(op, allow_error=True, source_id='main', **args)
        state = answer.get('state') or {}
        steps.append({'phase': phase, 'kind': label, 'op': op, 'at_s': round(time.monotonic() - started, 2),
                      'ok': answer.get('ok') is True, 'error': (answer.get('error') or {}).get('code'),
                      'output': state.get('output'), 'issues': state.get('issues'), 'last_fault': state.get('last_fault')})
        return (answer.get('result') or {}).get('filter_id')

    def later(phase, label, seconds):
        time.sleep(seconds)
        state = owner.call('status')['state']
        steps.append({'phase': phase, 'kind': label, 'op': 'status', 'at_s': round(time.monotonic() - started, 2), 'ok': True,
                      'error': None, 'output': state['output'], 'issues': state['issues'], 'last_fault': state['last_fault']})

    def steady(name, seconds=1.4):   # the middle of a stretch in which nothing changes
        time.sleep(seconds / 2)
        marks[name] = time.monotonic() - started
        time.sleep(seconds / 2)

    time.sleep(1.5)
    for kind in kinds:   # defaults, as the "add" button and add_video_filter leave them
        filter_id = step('each kind', kind, 'add_video_filter', kind=kind)
        later('each kind', kind, .25)
        if filter_id is None:
            continue
        for enabled in (False, True):
            step('each kind', kind, 'set_video_filter_enabled', filter_id=filter_id, enabled=enabled)
            later('each kind', kind, .2)
        step('each kind', kind, 'remove_video_filter', filter_id=filter_id)
        later('each kind', kind, .2)

    steady('plain')
    crop = step('sized', 'crop', 'add_video_filter', kind='crop')
    step('sized', 'crop', 'update_video_filter', filter_id=crop, settings={'kind': 'crop', **SIZED['crop']})
    steady('crop')
    for enabled in (False, True):
        step('sized', 'crop', 'set_video_filter_enabled', filter_id=crop, enabled=enabled)
        later('sized', 'crop', .5)
    scale = step('sized', 'scale', 'add_video_filter', kind='scale')
    steady('crop_then_default_scale')   # a new scale fits the canvas until its settings arrive: a look of its own
    step('sized', 'scale', 'update_video_filter', filter_id=scale, settings={'kind': 'scale', **SIZED['scale']})
    steady('crop_then_scale')
    step('sized', 'crop', 'remove_video_filter', filter_id=crop)
    steady('scale')
    for enabled in (False, True):
        step('sized', 'scale', 'set_video_filter_enabled', filter_id=scale, enabled=enabled)
        later('sized', 'scale', .5)
    step('sized', 'scale', 'remove_video_filter', filter_id=scale)
    later('sized', 'scale', .5)

    for kind in ('crop', 'scale'):   # with their defaults neither changes the picture
        for _ in range(rounds):
            filter_id = step('rapid', kind, 'add_video_filter', kind=kind)
            time.sleep(pause)
            step('rapid', kind, 'remove_video_filter', filter_id=filter_id)
            time.sleep(pause)
    for _ in range(10):   # back to back
        pair = [step('rapid', kind, 'add_video_filter', kind=kind) for kind in ('crop', 'scale')]
        for kind, filter_id in zip(('crop', 'scale'), pair):
            step('rapid', kind, 'remove_video_filter', filter_id=filter_id)
    later('rapid', 'crop', .5)

    stopped = time.monotonic() - started
    commits = {name: count - counted.get(name, 0) for name, count in live_commits().items()} | {
        'expected': sum(1 for s in steps if s['op'] in ('add_video_filter', 'remove_video_filter', 'set_video_filter_enabled'))}
    owner.call('stop_output', allow_error=True)
    for _ in range(400):
        state = owner.call('status')['state']
        if state['output'] in ('idle', 'error') and not state['output_lifecycle']['native_busy']:
            break
        time.sleep(.1)
    (out / 'live-every-kind.steps.json').write_text(json.dumps(steps, indent=1) + '\n')
    stopped_by = [s for s in steps if not (s['ok'] and s['output'] == 'recording' and not s['issues'] and not s['last_fault'])]
    by_kind = {kind: sum(1 for s in steps if s['phase'] == 'each kind' and s['kind'] == kind and s['op'] != 'status') for kind in kinds}
    check('every kind added, disabled, enabled and removed while recording: the recording goes on',
          not [s for s in stopped_by if s['phase'] == 'each kind'] and all(count == 4 for count in by_kind.values()),
          kinds=kinds, commands_per_kind=by_kind, first_failure=next((s for s in stopped_by if s['phase'] == 'each kind'), None))
    check('crop and scale that change the source size, edited while recording: the recording goes on',
          not [s for s in stopped_by if s['phase'] == 'sized'], commands=sum(1 for s in steps if s['phase'] == 'sized' and s['op'] != 'status'),
          first_failure=next((s for s in stopped_by if s['phase'] == 'sized'), None))
    rapid = [s for s in steps if s['phase'] == 'rapid' and s['op'] != 'status']
    check('crop and scale added and removed in quick succession while recording: the recording goes on',
          not [s for s in stopped_by if s['phase'] == 'rapid'] and len(rapid) == 4 * rounds + 40, commands=len(rapid),
          first_failure=next((s for s in stopped_by if s['phase'] == 'rapid'), None))

    check('every change to what the chain draws was attached between two frames, none late',
          commits.get('late') == 0 and commits.get('between_frames') == commits['expected'], **commits)

    assert path.is_file(), f'no recording produced: {state["output"]} {state["output_failure"]}'
    media = out / 'live-every-kind.mkv'
    shutil.copy2(path, media)
    probe = json.loads(subprocess.run(['ffprobe', '-v', 'error', '-count_frames', '-show_entries',
                                       'stream=codec_type,codec_name,width,height,nb_read_frames', '-of', 'json', str(media)],
                                      check=True, capture_output=True, text=True).stdout)['streams']
    video = [s for s in probe if s['codec_type'] == 'video']
    stamps = sorted(float(line) for line in subprocess.run(
        ['ffprobe', '-v', 'error', '-select_streams', 'v:0', '-show_entries', 'packet=pts_time', '-of', 'csv=p=0', str(media)],
        check=True, capture_output=True, text=True).stdout.split() if line and line != 'N/A')
    frames = int(video[0]['nb_read_frames']) if video else 0
    longest = max((b - a for a, b in zip(stamps, stamps[1:])), default=None)
    report['live_every_kind'] = {'file': media.name, 'bytes': media.stat().st_size, 'streams': probe, 'frames': frames,
                                 'recorded_for_s': round(stopped, 2), 'first_pts': stamps[0] if stamps else None,
                                 'last_pts': stamps[-1] if stamps else None, 'longest_gap_between_frames_s': longest}
    check('the recording is one continuous stream from start to stop',
          len(video) == 1 and video[0]['codec_name'] == 'h264' and (int(video[0]['width']), int(video[0]['height'])) == (W, H)
          and len(stamps) == frames and frames >= (stopped - 1.5) * fps and longest is not None and longest <= 2.5 / fps
          and state['output'] == 'idle' and not state['last_fault'],
          frames=frames, expected_at_least=int((stopped - 1.5) * fps), recorded_for_s=round(stopped, 2),
          longest_gap_between_frames_s=longest, output_after_stop=state['output'], last_fault=state['last_fault'])

    # One row through the three colour blocks of the pattern, for every frame.
    rows = subprocess.run(['ffmpeg', '-v', 'error', '-i', str(media), '-vf', 'format=rgb24,crop=960:1:0:75', '-f', 'rawvideo', '-pix_fmt', 'rgb24', '-'],
                          check=True, capture_output=True).stdout
    assert len(rows) == frames * W * 3
    row = lambda n: rows[n * W * 3:(n + 1) * W * 3]
    looks = {name: row(min(frames - 1, int(marks[name] * fps))) for name in marks}
    apart = {f'{a} / {b}': row_deviation(looks[a], looks[b]) for a in looks for b in looks if a < b}
    first = max(0, int(marks['plain'] * fps))
    worst, broken, seen = 0, [], {name: 0 for name in looks}
    for n in range(first, frames):
        scores = {name: row_deviation(row(n), reference) for name, reference in looks.items()}
        name = min(scores, key=scores.get)
        worst = max(worst, scores[name])
        if scores[name] > 12:
            broken.append({'frame': n, 'at_s': round(n / fps, 2), 'nearest': name, 'pixels_off': scores[name]})
        else:
            seen[name] += 1
    for item in broken[:3]:
        subprocess.run(['ffmpeg', '-v', 'error', '-y', '-i', str(media), '-vf', f'select=eq(n\\,{item["frame"]})', '-frames:v', '1',
                        str(out / f'live-broken-frame-{item["frame"]}.png')], check=True)
    for name in looks:
        subprocess.run(['ffmpeg', '-v', 'error', '-y', '-i', str(media), '-vf', f'select=eq(n\\,{min(frames - 1, int(marks[name] * fps))})',
                        '-frames:v', '1', str(out / f'live-look-{name}.png')], check=True)
    check('every frame recorded during the crop and scale edits shows the layer whole',
          not broken and min(apart.values()) > 100 and all(seen.values()),
          frames_checked=frames - first, frames_per_look=seen, broken_frames=len(broken), first_broken=broken[:5],
          worst_pixels_off=worst, pixels_apart_between_looks=apart)


if __name__ == '__main__':
    raise SystemExit(main())
