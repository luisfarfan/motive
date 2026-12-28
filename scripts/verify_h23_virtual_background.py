#!/usr/bin/env python3
"""H23: real libobs evidence for «Fondo virtual».

Starts one development owner from this checkout (data and socket under ./var),
drives it only through its control socket and judges Program frames. All
content is controlled: a green-screen clip and a background clip generated
here with ffmpeg, a generated PNG, and one illustration that already lives in
this repository (design/claude-design) turned into a moving clip for the
person segmentation. No camera, capture permission, network or other Motive
instance is used. Only the process started here is stopped, by pid. Media
stays in the ignored output directory.

  --measure        also measures the cost of person segmentation at 720p30 and
                   1080p30 for each quality (about four minutes more).
  --measure-only   only that measurement. Every row carries the load average
                   and the GPU use of the machine, because other work on the
                   same Mac changes the numbers.
"""
import argparse
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from verify_h23_video_filters import DATA, ROOT, SOCKET, BINARY, Owner, import_asset, layer_of, png  # noqa: E402

ILLUSTRATION = ROOT / 'design/claude-design/studio-fase-1/assets/59e35133f1a0541ebc6b2174968e116e.jpg'
MAGENTA = (255, 0, 255)
GREEN_SCREEN = {'kind': 'green_screen', 'key_color': None, 'similarity': 400, 'smoothness': 80, 'spill': 100}
SEGMENTATION = {'kind': 'segmentation', 'quality': 'balanced', 'edge_softness': 0.5, 'edge_shift': 0.0}
BEACH = {'kind': 'bundled', 'name': 'beach'}
Owner.REPEATABLE |= {'virtual_background', 'virtual_background_capabilities', 'detect_virtual_background_key'}


def ffmpeg(*args):
    subprocess.run(['ffmpeg', '-v', 'error', '-y', *map(str, args)], check=True)


def clip(path, *args):
    ffmpeg(*args, '-c:v', 'libx264', '-pix_fmt', 'yuv420p', '-crf', '12', '-colorspace', 'bt709',
           '-color_primaries', 'bt709', '-color_trc', 'bt709', '-an', path)
    os.chmod(path, 0o600)


def green_clip(path, colour):
    """A red square travelling an ellipse over one flat backdrop colour, 1280x720, 30 fps, 6 s."""
    clip(path, '-f', 'lavfi', '-i', f'color=c={colour}:s=1280x720:r=30:d=6', '-f', 'lavfi', '-i', 'color=c=0xd02030:s=220x220:r=30:d=6',
         '-filter_complex', "[0][1]overlay=x='530+380*sin(2*PI*t/3)':y='250+120*cos(2*PI*t/3)',format=yuv420p")


def person_clip(path, width, height):
    """The repository's illustrated presenter, panned slowly so the subject moves, 30 fps, 8 s.

    Vision is trained on real people: on this illustration its matte depends on the
    framing, so the pan stays inside the range where it finds the whole figure."""
    clip(path, '-loop', '1', '-t', '8', '-r', '30', '-i', ILLUSTRATION, '-vf',
         f"scale={width * 21 // 20}:{height * 21 // 20},"
         f"crop={width}:{height}:x='{width * 42 // 1280}+{width * 22 // 1280}*sin(2*PI*t/8)':y={height // 20}")


def decode(path, width, height):
    data = subprocess.run(['ffmpeg', '-v', 'error', '-i', str(path), '-vf', f'scale={width}:{height}:flags=bilinear',
                           '-frames:v', '1', '-f', 'rawvideo', '-pix_fmt', 'rgb24', '-'], check=True, capture_output=True).stdout
    assert len(data) == width * height * 3, f'{path}: unexpected frame size {len(data)}'
    return data


class Frame:
    def __init__(self, data, width, height):
        self.data, self.width, self.height = data, width, height

    def at(self, x, y):
        i = (int(y) * self.width + int(x)) * 3
        return tuple(self.data[i:i + 3])

    def mean(self, x0, y0, x1, y1):
        total, count = [0, 0, 0], 0
        for y in range(y0, y1, 2):
            for x in range(x0, x1, 2):
                for c, v in enumerate(self.at(x, y)):
                    total[c] += v
                count += 1
        return tuple(round(v / count, 1) for v in total)

    def deviation(self, x0, y0, x1, y1):
        """Standard deviation of luma: how much detail a region holds."""
        values = [sum(self.at(x, y)) / 3 for y in range(y0, y1, 2) for x in range(x0, x1, 2)]
        mean = sum(values) / len(values)
        return round((sum((v - mean) ** 2 for v in values) / len(values)) ** .5, 2)

    def blob(self, match):
        """Pixel count and centroid of the pixels `match` accepts (every 2nd pixel)."""
        count = sx = sy = 0
        for y in range(0, self.height, 2):
            for x in range(0, self.width, 2):
                if match(self.at(x, y)):
                    count, sx, sy = count + 1, sx + x, sy + y
        return count * 4, (round(sx / count), round(sy / count)) if count else None


def near(a, b, tolerance=14):
    return all(abs(p - q) <= tolerance for p, q in zip(a, b))


def is_red(p):
    return p[0] > 150 and p[1] < 90 and p[2] < 90


def difference(a, b):
    total = changed = 0
    step = 3 * 7
    for i in range(0, len(a.data), step):
        d = abs(a.data[i] - b.data[i]) + abs(a.data[i + 1] - b.data[i + 1]) + abs(a.data[i + 2] - b.data[i + 2])
        total += d
        changed += d > 24
    samples = len(range(0, len(a.data), step))
    return round(total / samples / 3, 3), round(changed / samples, 4)


class Suite:
    def __init__(self, owner, out):
        self.owner, self.out, self.checks = owner, out, []
        self.width, self.height = 960, 540

    def check(self, name, passed, **detail):
        self.checks.append({'name': name, 'status': 'PASS' if passed else 'FAIL', **detail})
        print(('PASS ' if passed else 'FAIL ') + name, json.dumps(detail), flush=True)

    def snapshot(self, name, settle=.6):
        time.sleep(settle)
        self.owner.call('snapshot')
        target = self.out / f'{name}.png'
        shutil.copy2(DATA / 'evidence/preview.png', target)
        return Frame(decode(target, self.width, self.height), self.width, self.height)

    def until(self, name, expect, seconds=12):
        """Snapshots until `expect(frame)` holds: a first effect or a first matte takes a moment."""
        deadline = time.monotonic() + seconds
        while True:
            frame = self.snapshot(name)
            verdict = expect(frame)
            if verdict or time.monotonic() > deadline:
                return frame, bool(verdict)

    def set(self, source, mode, background, **kwargs):
        return self.owner.call('set_virtual_background', source_id=source, mode=mode, background=background, **kwargs)

    def state(self, source):
        return self.owner.call('virtual_background', source_id=source)['result']

    def chain(self, source):
        return [(f['id'], f['settings']['kind']) for f in self.owner.call('video_filters', source_id=source)['result']['filters']]


def scene_with(owner, name, width=960, height=540):
    scene = owner.call('create_scene', name=name)['state']['project']['graph']['active_scene']
    floor = owner.call('create_overlay', scene_id=scene, name='Suelo magenta', definition={
        'kind': 'shape', 'shape': 'rectangle', 'width': width, 'height': height, 'color': 0xff00ff, 'opacity': 1,
        'border_color': None, 'border_width': 0})
    owner.call('set_transform', scene_id=scene, layer_id=layer_of(floor['state'], scene, floor['result']['source_id']),
               variant='horizontal', transform={'x': 0, 'y': 0, 'width': 960, 'height': 540, 'visible': True, 'order': 0})
    return scene


def video_layer(owner, scene, name, asset):
    created = owner.call('create_overlay', scene_id=scene, name=name, definition={
        'kind': 'video', 'asset_id': asset['id'], 'opacity': 1, 'looping': True})
    source = created['result']['source_id']
    layer = layer_of(created['state'], scene, source)
    owner.call('set_transform', scene_id=scene, layer_id=layer, variant='horizontal',
               transform={'x': 0, 'y': 0, 'width': 960, 'height': 540, 'visible': True, 'order': 1})
    return source, layer


def drop(owner, scene, source):
    """Removes a source and the one layer that shows it."""
    state = owner.call('status')['state']
    owner.call('remove_layer', scene_id=scene, layer_id=layer_of(state, scene, source))
    owner.call('remove_source', source_id=source)


def run(owner, suite, out, report, measure):
    check = suite.check
    if measure == 'only':
        inbox = DATA / 'imports'
        inbox.mkdir(parents=True, exist_ok=True)
        person_clip(inbox / 'vb-person-720.mp4', 1280, 720)
        assets = {'person-720.mp4': import_asset(owner, 'vb-person-720.mp4')}
        report['cost'] = measure_cost(owner, suite, scene_with(owner, 'Fondo virtual · coste'), assets, inbox)
        check('cost measured at 720p30 and 1080p30', all(len(v) == 5 for v in report['cost']['runs'].values()))
        return
    capabilities = owner.call('virtual_background_capabilities')['result']
    report['capabilities'] = capabilities
    check('both modes and the backdrop are registered in libobs',
          all(m['available'] for m in capabilities['modes']) and capabilities['backgrounds']['available'],
          modes={m['kind']: m['available'] for m in capabilities['modes']},
          bundled=[b['name'] for b in capabilities['backgrounds']['bundled']])

    inbox = DATA / 'imports'
    inbox.mkdir(parents=True, exist_ok=True)
    green_clip(inbox / 'vb-green.mp4', '0x00ff00')
    green_clip(inbox / 'vb-cloth.mp4', '0x2a9d4f')   # a dim, real-looking cloth
    clip(inbox / 'vb-waves.mp4', '-f', 'lavfi', '-i', 'testsrc2=s=640x360:r=30:d=4')   # a moving background of our own
    png(inbox / 'vb-own.png', 640, 360, lambda x, y: (255, 200, 0) if (x // 80 + y // 80) % 2 else (20, 40, 160))
    person_clip(inbox / 'vb-person-720.mp4', 1280, 720)
    assets = {name: import_asset(owner, f'vb-{name}') for name in ['green.mp4', 'cloth.mp4', 'waves.mp4', 'own.png', 'person-720.mp4']}
    report['assets'] = {k: {f: v[f] for f in ('id', 'kind', 'width', 'height', 'duration_ms')} for k, v in assets.items()}

    # ------------------------------------------------------------------ mode 1
    scene = scene_with(owner, 'Fondo virtual · pantalla verde')
    src, layer = video_layer(owner, scene, 'Clip pantalla verde', assets['green.mp4'])
    points = [(100, 30), (480, 30), (860, 30), (100, 510), (860, 510)]   # never crossed by the square
    before, ready = suite.until('green-before', lambda f: f.blob(is_red)[0] > 15000 and f.at(100, 30)[1] > 200)
    key = before.at(100, 30)
    check('unfiltered clip: a red square over the green backdrop', ready and all(near(before.at(*p), key, 6) for p in points),
          backdrop=key, square_pixels=before.blob(is_red)[0])

    detected = owner.call('detect_virtual_background_key', source_id=src)['result']['detection']
    colour = (detected['color'] >> 16, (detected['color'] >> 8) & 255, detected['color'] & 255)
    check('«Detectar color» returns the backdrop colour of the live frame',
          near(colour, key, 8) and detected['border_coverage'] > .95 and .8 < detected['coverage'] < .97, detection=detected, rgb=colour)
    refused = owner.call('detect_virtual_background_key', source_id='main', allow_error=True)
    check('a frame without a backdrop is refused, not guessed', (refused.get('error') or {}).get('code') == 'KEY_COLOR_NOT_DETECTED',
          error=refused.get('error'))

    applied = suite.set(src, GREEN_SCREEN, BEACH)
    result = applied['result']
    beach = Frame(decode(DATA / 'backgrounds/beach-v1.png', 960, 540), 960, 540)
    after, ready = suite.until('green-after-beach', lambda f: all(near(f.at(*p), beach.at(*p), 16) for p in points))
    count, centre = after.blob(is_red)
    check('one click: the backdrop becomes the beach and the square stays',
          ready and 20000 < count < 34000 and result['key_detection']['detected'],
          key_detection=result['key_detection'], chain=suite.chain(src), square_pixels=count, square_centre=centre,
          beach_points=[(after.at(*p), beach.at(*p)) for p in points])
    later = suite.snapshot('green-after-beach-later', settle=.9)
    check('the subject keeps moving over a still background',
          later.blob(is_red)[1] != centre and all(near(later.at(*p), beach.at(*p), 16) for p in points),
          centres=[centre, later.blob(is_red)[1]])
    state = suite.state(src)
    status = applied['state']['video_filters']
    check('the feature is what «Filtros» and status show',
          [k for _, k in suite.chain(src)] == ['chroma_key', 'backdrop']
          and state['virtual_background']['mode']['kind'] == 'green_screen'
          and state['virtual_background']['background'] == BEACH
          and status['virtual_backgrounds'][0]['source_id'] == src
          and state['runtime']['keyer']['type'] == 'chroma_key_filter_v2' and state['runtime']['backdrop']['type'] == 'motive_backdrop_filter'
          and state['runtime']['backdrop']['backdrop']['media_loaded'],
          state=state['virtual_background'], runtime=state['runtime'], status_entry=status['virtual_backgrounds'])

    ids = suite.chain(src)
    tuned = {**GREEN_SCREEN, 'key_color': detected['color'], 'similarity': 520, 'smoothness': 40, 'spill': 10}
    suite.set(src, tuned, {'kind': 'color', 'color': 0x336699})
    flat, ready = suite.until('green-colour', lambda f: all(near(f.at(*p), (0x33, 0x66, 0x99), 3) for p in points))
    check('sliders and a solid colour edit the same two filters in place',
          ready and suite.chain(src) == ids and suite.state(src)['virtual_background']['mode'] == tuned,
          colour=[flat.at(*p) for p in points], chain=suite.chain(src))

    suite.set(src, tuned, {'kind': 'asset', 'asset_id': assets['own.png']['id']})
    own, ready = suite.until('green-own-image', lambda f: near(f.at(30, 30), (20, 40, 160), 10) and near(f.at(150, 30), (255, 200, 0), 10))
    check('an imported image of the owner is a background (cover fit)', ready, points=[own.at(30, 30), own.at(150, 30)])

    suite.set(src, tuned, {'kind': 'asset', 'asset_id': assets['waves.mp4']['id']})
    first, ready = suite.until('green-video-a', lambda f: not near(f.at(100, 30), (20, 40, 160), 10) and f.blob(is_red)[0] > 15000)
    second = suite.snapshot('green-video-b', settle=.8)
    moved = difference(first, second)
    runtime = suite.state(src)['runtime']['backdrop']['backdrop']
    check('an imported video plays as background', ready and moved[1] > .2 and runtime['mode'] == 'video' and runtime['media_width'] == 640,
          changed_between_frames=moved, runtime=runtime)

    suite.set(src, tuned, {'kind': 'none'})
    clear, ready = suite.until('green-transparent', lambda f: all(near(f.at(*p), MAGENTA, 8) for p in points))
    check('without a background the layer below shows through', ready and [k for _, k in suite.chain(src)] == ['chroma_key'],
          points=[clear.at(*p) for p in points], chain=suite.chain(src))

    # The background is drawn by the source itself: it follows the layer.
    suite.set(src, tuned, BEACH)
    owner.call('set_transform', scene_id=scene, layer_id=layer, variant='horizontal',
               transform={'x': 480, 'y': 270, 'width': 480, 'height': 270, 'visible': True, 'order': 1})
    small, ready = suite.until('green-moved-layer', lambda f: near(f.at(100, 30), MAGENTA, 8) and near(f.at(720, 285), beach.at(480, 30), 22))
    check('moving and resizing the layer moves its background with it',
          ready and near(small.at(470, 400), MAGENTA, 8) and near(small.at(950, 530), beach.at(940, 520), 30),
          outside=[small.at(100, 30), small.at(470, 400)], inside=[small.at(720, 285), small.at(950, 530)])
    owner.call('set_transform', scene_id=scene, layer_id=layer, variant='horizontal',
               transform={'x': 480, 'y': 270, 'width': 480, 'height': 270, 'visible': False, 'order': 1})
    hidden = suite.snapshot('green-hidden-layer')
    check('hiding the layer hides its background', near(hidden.at(720, 285), MAGENTA, 8) and near(hidden.at(950, 530), MAGENTA, 8),
          inside=[hidden.at(720, 285), hidden.at(950, 530)])
    owner.call('set_transform', scene_id=scene, layer_id=layer, variant='horizontal',
               transform={'x': 0, 'y': 0, 'width': 960, 'height': 540, 'visible': True, 'order': 1})

    # Invalid requests leave the chain alone.
    chain = suite.chain(src)
    rejected = {}
    for name, mode, background in [
        ('blur with green screen', tuned, {'kind': 'blur', 'radius': 20}),
        ('similarity 0', {**tuned, 'similarity': 0}, BEACH),
        ('unknown bundled', tuned, {'kind': 'bundled', 'name': 'mars'}),
        ('raw path', tuned, {'kind': 'file', 'path': '/etc/hosts'}),
        ('lut asset as background', tuned, {'kind': 'asset', 'asset_id': 'asset-' + '0' * 64}),
    ]:
        rejected[name] = (owner.call('set_virtual_background', allow_error=True, source_id=src, mode=mode, background=background).get('error') or {}).get('code')
    rejected['unsupported source'] = (owner.call('set_virtual_background', allow_error=True, source_id='main', mode=tuned, background=BEACH).get('error') or {}).get('code')
    check('invalid requests are rejected and change nothing',
          rejected == {'blur with green screen': 'VIRTUAL_BACKGROUND_BLUR_NEEDS_SEGMENTATION', 'similarity 0': 'INVALID_FILTER_SETTINGS',
                       'unknown bundled': 'INVALID_ARGUMENT', 'raw path': 'INVALID_ARGUMENT', 'lut asset as background': 'ASSET_UNAVAILABLE',
                       'unsupported source': 'VIRTUAL_BACKGROUND_UNSUPPORTED_SOURCE'} and suite.chain(src) == chain, codes=rejected)

    # Save, switch off, load: the feature comes back from the project file.
    reference = suite.until('green-before-save', lambda f: all(near(f.at(*p), beach.at(*p), 16) for p in points))[0]
    owner.call('save_project')
    saved = json.loads((DATA / 'project.json').read_text())
    owner.call('clear_virtual_background', source_id=src)
    off, ready = suite.until('green-cleared', lambda f: all(near(f.at(*p), key, 6) for p in points))
    check('switching it off removes both filters and restores the source', ready and suite.chain(src) == []
          and suite.state(src)['virtual_background'] is None, chain=suite.chain(src), points=[off.at(*p) for p in points])
    owner.call('load_project')
    loaded, ready = suite.until('green-after-load', lambda f: all(near(f.at(*p), beach.at(*p), 16) for p in points))
    check('the project file is v8 and restores the virtual background',
          saved['version'] == 8 and ready and suite.state(src)['virtual_background']['background'] == BEACH
          and all(near(loaded.at(*p), reference.at(*p), 6) for p in points),
          version=saved['version'], state=suite.state(src)['virtual_background'])
    owner.call('clear_virtual_background', source_id=src)

    # A dim cloth is not pure green: the preset keys what it sees.
    drop(owner, scene, src)
    cloth, _ = video_layer(owner, scene, 'Clip tela real', assets['cloth.mp4'])
    raw, ready = suite.until('cloth-before', lambda f: f.blob(is_red)[0] > 15000 and f.at(100, 30)[1] > 100)
    applied = suite.set(cloth, GREEN_SCREEN, BEACH)['result']
    found = applied['key_detection']['detection']['color']
    keyed, ready = suite.until('cloth-after', lambda f: all(near(f.at(*p), beach.at(*p), 16) for p in points))
    count = keyed.blob(is_red)[0]
    check('a dim green cloth is keyed with its own sampled colour',
          ready and 20000 < count < 34000 and near((found >> 16, (found >> 8) & 255, found & 255), raw.at(100, 30), 8)
          and applied['virtual_background']['mode']['key_color'] == found,
          sampled=f'{found:06x}', cloth_in_frame=raw.at(100, 30), square_pixels=count)
    drop(owner, scene, cloth)

    # ------------------------------------------------------------------ mode 2
    person, layer = video_layer(owner, scene, 'Clip persona', assets['person-720.mp4'])
    # Regions of the 960x540 frame: the lamp (background) and the sweater (subject).
    lamp, sweater, shelf, face = (120, 130, 220, 250), (400, 440, 560, 520), (640, 20, 840, 110), (468, 215, 500, 255)
    original, ready = suite.until('person-before', lambda f: f.mean(*sweater)[0] > 150)
    check('unfiltered illustration clip is on program', ready, sweater=original.mean(*sweater), lamp=original.mean(*lamp))

    suite.set(person, SEGMENTATION, BEACH)

    def matte_ready(_):
        keyer = suite.state(person)['runtime']['keyer']
        return keyer.get('segmentation', {}).get('matte_ready')
    replaced, ready = suite.until('person-beach', lambda f: matte_ready(f) and near(f.mean(*shelf), beach.mean(*shelf), 14), seconds=40)
    keyer = suite.state(person)['runtime']['keyer']['segmentation']
    check('without a green screen: Vision keeps the person and the room becomes the beach',
          ready and near(replaced.mean(*sweater), original.mean(*sweater), 16) and near(replaced.mean(*lamp), beach.mean(*lamp), 18)
          and near(replaced.mean(*face), original.mean(*face), 24) and keyer['failures'] == 0 and keyer['mask_width'] == 512,
          face=[original.mean(*face), replaced.mean(*face)], sweater=[original.mean(*sweater), replaced.mean(*sweater)], room=[replaced.mean(*shelf), beach.mean(*shelf)],
          chain=suite.chain(person), segmentation=keyer)

    suite.set(person, SEGMENTATION, {'kind': 'none'})
    matte, ready = suite.until('person-transparent', lambda f: near(f.mean(*shelf), MAGENTA, 10))
    check('without a background only the person remains', ready and near(matte.mean(*sweater), original.mean(*sweater), 16),
          room=matte.mean(*shelf), sweater=matte.mean(*sweater))

    suite.set(person, SEGMENTATION, {'kind': 'blur', 'radius': 40})
    # The lamp is a small bright spot: blurred, its peak falls and the room keeps its colour.
    peak = max(sum(original.at(x, y)) for y in range(lamp[1], lamp[3], 2) for x in range(lamp[0], lamp[2], 2))
    blurred, ready = suite.until('person-blur', lambda f: max(sum(f.at(x, y)) for y in range(lamp[1], lamp[3], 2) for x in range(lamp[0], lamp[2], 2)) < peak - 60)
    soft = max(sum(blurred.at(x, y)) for y in range(lamp[1], lamp[3], 2) for x in range(lamp[0], lamp[2], 2))
    check('blur keeps the real room, out of focus, and the person sharp',
          ready and [k for _, k in suite.chain(person)] == ['person_segmentation']
          and near(blurred.mean(*sweater), original.mean(*sweater), 10) and near(blurred.mean(*shelf), original.mean(*shelf), 12),
          lamp_peak=[peak, soft], sweater=[original.mean(*sweater), blurred.mean(*sweater)], chain=suite.chain(person))

    # Quality levels, same subject, same background.
    report['quality'] = {}
    for quality in ['fast', 'balanced', 'accurate']:
        mattes = suite.state(person)['runtime']['keyer']['segmentation']['masks']
        suite.set(person, {**SEGMENTATION, 'quality': quality}, BEACH)
        expected = {'fast': 384, 'balanced': 512, 'accurate': 1024}[quality]
        deadline = time.monotonic() + 45
        while time.monotonic() < deadline:   # the first matte of a level loads its model
            keyer = suite.state(person)['runtime']['keyer']['segmentation']
            if keyer['quality'] == quality and keyer['vision_input_width'] == expected and keyer['masks'] >= mattes + 8:
                break
            time.sleep(.5)
        frame = suite.snapshot(f'person-quality-{quality}')
        kept = near(frame.mean(*sweater), original.mean(*sweater), 16)
        report['quality'][quality] = {'mask': [keyer['mask_width'], keyer['mask_height']], 'vision_input': [keyer['vision_input_width'], keyer['vision_input_height']],
                                      'person_kept': kept, 'sweater': frame.mean(*sweater), 'room_replaced': near(frame.mean(*shelf), beach.mean(*shelf), 14)}
    check('balanced and accurate separate the illustrated person; every level replaces the room',
          report['quality']['balanced']['person_kept'] and report['quality']['accurate']['person_kept']
          and all(q['room_replaced'] for q in report['quality'].values()), **report['quality'])

    # Mode switch on the same source: the keyer is replaced in place.
    ids = suite.chain(person)
    suite.set(person, {**GREEN_SCREEN, 'key_color': 0x00ff00}, BEACH)
    switched = suite.chain(person)
    check('switching mode replaces the keyer and keeps the backdrop filter',
          [k for _, k in switched] == ['chroma_key', 'backdrop'] and switched[1] == ids[1] and switched[0][0] != ids[0], before=ids, after=switched)
    owner.call('clear_virtual_background', source_id=person)
    drop(owner, scene, person)

    if measure:
        report['cost'] = measure_cost(owner, suite, scene, assets, inbox)
        check('cost measured at 720p30 and 1080p30', all(len(v) == 5 for v in report['cost']['runs'].values()),
              runs={k: list(v) for k, v in report['cost']['runs'].items()})


def cpu_seconds(pid):
    """Cumulative CPU time of the owner, user plus system."""
    text = subprocess.run(['ps', '-o', 'time=', '-p', str(pid)], capture_output=True, text=True, check=True).stdout.strip()
    parts = [float(p) for p in re.split('[:]', text)]
    return sum(p * 60 ** i for i, p in enumerate(reversed(parts)))


def gpu_utilisation():
    """Whole-machine GPU utilisation as IOAccelerator reports it; no privileges needed."""
    text = subprocess.run(['ioreg', '-r', '-d', '1', '-w', '0', '-c', 'IOAccelerator'], capture_output=True, text=True).stdout
    values = [int(v) for v in re.findall(r'"Device Utilization %"=(\d+)', text)]
    return max(values) if values else None


def sample(owner, source, seconds=15):
    """CPU, GPU and the filter's own counters over one window."""
    def counters():
        state = owner.call('virtual_background', source_id=source)['result']['runtime']['keyer']
        return state.get('segmentation') if isinstance(state, dict) else None, owner.call('status')['state']['stats']
    first, stats0 = counters()
    cpu0, started, gpu = cpu_seconds(owner.pid), time.monotonic(), []
    while time.monotonic() - started < seconds:
        time.sleep(1)
        gpu.append(gpu_utilisation())
    elapsed, cpu1 = time.monotonic() - started, cpu_seconds(owner.pid)
    last, stats1 = counters()
    gpu = [g for g in gpu if g is not None]
    row = {'load_average_1m': round(os.getloadavg()[0], 1), 'seconds': round(elapsed, 1), 'process_cpu_percent': round((cpu1 - cpu0) / elapsed * 100, 1),
           'system_gpu_percent': round(sum(gpu) / len(gpu), 1) if gpu else None,
           'rendered_fps': round((stats1['rendered_frames'] - stats0['rendered_frames']) / elapsed, 2),
           'lagged_frames': stats1['lagged_frames'] - stats0['lagged_frames']}
    if first and last:
        d = {k: last[k] - first[k] for k in last if isinstance(last[k], int) and not isinstance(last[k], bool)}
        ms = lambda total, count: round(d[total] / d[count] / 1e6, 2) if d.get(count) else None
        row.update({'filter_frames': d['frames'], 'filter_ms_per_frame': ms('render_ns_total', 'frames'),
                    'readback_ms': ms('readback_ns_total', 'readbacks'), 'mattes_per_second': round(d['masks'] / elapsed, 2),
                    'inference_ms': ms('inference_ns_total', 'masks'), 'inference_ms_max': round(last['inference_ns_max'] / 1e6, 2),
                    'matte_age_ms': ms('mask_lag_ns_total', 'mask_uploads'), 'failures': d['failures'],
                    'paced_skips': d.get('skipped_paced'),
                    'vision_input': [last['vision_input_width'], last['vision_input_height']], 'mask': [last['mask_width'], last['mask_height']],
                    'source': [last['source_width'], last['source_height']]})
    return row


def measure_cost(owner, suite, scene, assets, inbox):
    """One person clip at the canvas resolution, alone on program, for each setting."""
    person_clip(inbox / 'vb-person-1080.mp4', 1920, 1080)
    assets['person-1080.mp4'] = import_asset(owner, 'vb-person-1080.mp4')
    cost = {'build': 'debug', 'gpu_before_percent': gpu_utilisation(), 'load_average_before': [round(v, 1) for v in os.getloadavg()], 'machine': subprocess.run(['sysctl', '-n', 'machdep.cpu.brand_string'], capture_output=True, text=True).stdout.strip(),
            'os': subprocess.run(['sw_vers', '-productVersion'], capture_output=True, text=True).stdout.strip(),
            'gpu_note': 'IOAccelerator utilisation of the whole machine, other applications included', 'runs': {}}
    for resolution, name, size in [('hd720', 'person-720.mp4', (1280, 720)), ('full_hd1080', 'person-1080.mp4', (1920, 1080))]:
        owner.call('configure_video', video={'version': 1, 'resolution': resolution, 'fps': 30, 'coordinate_space': 'design960'})
        suite.width, suite.height = size
        source, _ = video_layer(owner, scene, f'Clip persona {resolution}', assets[name])
        time.sleep(4)
        runs = {'off': sample(owner, source)}
        for quality in ['fast', 'balanced', 'accurate']:
            suite.set(source, {**SEGMENTATION, 'quality': quality}, BEACH)
            time.sleep(10)   # model load and effect compilation are not steady state
            runs[quality] = sample(owner, source)
            print(resolution, quality, json.dumps(runs[quality]), flush=True)
        suite.set(source, SEGMENTATION, {'kind': 'blur', 'radius': 24})
        time.sleep(4)
        runs['balanced_blur'] = sample(owner, source)
        try:   # a picture of the measured setting; the numbers do not depend on it
            suite.snapshot(f'cost-{resolution}-blur')
        except AssertionError as error:
            runs['balanced_blur']['snapshot_error'] = str(error)
        owner.call('clear_virtual_background', source_id=source)
        drop(owner, scene, source)
        cost['runs'][resolution] = runs
    owner.call('configure_video', video={'version': 1, 'resolution': 'legacy540', 'fps': 30, 'coordinate_space': 'design960'})
    suite.width, suite.height = 960, 540
    return cost


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', required=True, type=pathlib.Path)
    parser.add_argument('--measure', action='store_true')
    parser.add_argument('--measure-only', action='store_true')
    args = parser.parse_args()
    assert ILLUSTRATION.is_file(), 'The repository illustration is missing'
    out = args.output.absolute()
    out.mkdir(parents=True, exist_ok=False)
    owner = Owner(out)
    report = {'status': 'FAIL', 'owner_pid': owner.pid, 'binary': str(BINARY),
              'commit': subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip(),
              'dirty': bool(subprocess.check_output(['git', 'status', '--porcelain'], cwd=ROOT, text=True).strip())}
    suite = Suite(owner, out)
    try:
        run(owner, suite, out, report, 'only' if args.measure_only else args.measure)
        report['status'] = 'PASS' if suite.checks and all(c['status'] == 'PASS' for c in suite.checks) else 'FAIL'
    except Exception as error:   # keep the partial evidence and the reason
        import traceback
        report['error'] = repr(error)
        report['traceback'] = traceback.format_exc()
        print(report['traceback'])
    finally:
        report['owner_exit'] = owner.stop()
        report['socket_removed'] = not SOCKET.exists()
        report['timeouts'] = owner.timeouts
        report['checks'] = suite.checks
        (out / 'report.json').write_text(json.dumps(report, indent=2) + '\n')
    print(json.dumps({'status': report['status'], 'checks': len(suite.checks),
                      'failed': [c['name'] for c in suite.checks if c['status'] != 'PASS'],
                      'error': report.get('error'), 'output': str(out)}))
    return int(report['status'] != 'PASS')


if __name__ == '__main__':
    raise SystemExit(main())
