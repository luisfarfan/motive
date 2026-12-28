#!/usr/bin/env python3
"""H23 evidence: vertical clips from real replays, decoded in full.

Starts this checkout's own target/Motive.app, saves replays of the built-in
pattern, overlays and test tone, makes a clip with every framing and stops that
one process by pid. Media goes to var/recordings and results to
var/evidence/h23-clips (both ignored by git).

Usage: verify_h23_clips.py horizontal|vertical|quick|live ...
"""
import hashlib
import json
import pathlib
import struct
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor

import verify_h23_formats as formats
from verify_h23_formats import App, DATA, run

OUT = DATA / 'evidence/h23-clips'
formats.OUT = OUT
RECORDINGS = DATA / 'recordings'
CAMERA = dict(x=640, y=32, width=288, height=162)


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def edges(path):
    """When the black scene and the silence begin, in seconds of this file."""
    times = sorted(float(x) for x in run('ffprobe', '-v', 'error', '-select_streams', 'v', '-show_entries',
                                         'packet=pts_time', '-of', 'default=nk=1:nw=1', path).stdout.split())
    raw = run('ffmpeg', '-nostdin', '-v', 'error', '-i', path, '-an', '-fps_mode', 'passthrough', '-vf',
              'scale=4:4:flags=area', '-pix_fmt', 'rgb24', '-f', 'rawvideo', '-').stdout
    assert len(raw) == 48 * len(times), (len(raw) / 48, len(times))
    dark = [max(raw[i:i + 48]) < 14 for i in range(0, len(raw), 48)]
    pcm = run('ffmpeg', '-nostdin', '-v', 'error', '-i', path, '-vn', '-af', 'aresample=async=1:first_pts=0', '-ac', '1',
              '-ar', '48000', '-f', 'f32le', '-').stdout
    samples = struct.unpack(f'<{len(pcm) // 4}f', pcm)
    quiet = [max(map(abs, samples[i:i + 240])) < .004 for i in range(0, len(samples) - 240, 240)]
    # A run of twenty 5 ms blocks tells the mute from a zero crossing.
    silent = [i * .005 for i in range(1, len(quiet) - 20) if all(quiet[i:i + 20]) and not quiet[i - 1]]
    return {'video': [times[i] for i in range(1, len(dark)) if dark[i] and not dark[i - 1]], 'audio': silent}


def shifts(source, clip, start, length):
    """Clip events minus the same source events moved to the clip start."""
    result = {}
    for kind in ('video', 'audio'):
        expected = [t - start for t in source[kind] if start + .3 < t < start + length - .3]
        found = [t for t in clip[kind] if .3 < t < length - .3]
        assert len(expected) == len(found) and found, (kind, expected, found)
        result[kind] = [round(1000 * (b - a), 1) for a, b in zip(expected, found)]
    result['av_error_ms'] = round(max(abs(a - v) for a, v in zip(result['audio'], result['video'])), 1)
    return result


def check(path, seconds, fps):
    data = json.loads(run('ffprobe', '-v', 'error', '-count_frames', '-show_streams', '-show_format', '-of', 'json', path).stdout)
    v = next(s for s in data['streams'] if s['codec_type'] == 'video')
    a = next(s for s in data['streams'] if s['codec_type'] == 'audio')
    assert (v['codec_name'], v['width'], v['height'], v['pix_fmt']) == ('h264', 1080, 1920, 'yuv420p'), v
    assert v['avg_frame_rate'] == f'{fps}/1' and a['codec_name'] == 'aac', (v['avg_frame_rate'], a)
    full = subprocess.run(['ffmpeg', '-nostdin', '-v', 'error', '-xerror', '-i', str(path), '-f', 'null', '-'],
                          capture_output=True, text=True)
    assert full.returncode == 0 and not full.stderr, full.stderr
    frames = int(v['nb_read_frames'])
    assert abs(frames - seconds * fps) <= 1, (frames, seconds * fps)
    assert abs(float(a['duration']) - seconds) < .06, (a['duration'], seconds)
    # The index comes first, so an upload page can read the file at once.
    head = path.read_bytes()
    assert head.index(b'moov') < head.index(b'mdat')
    return {'frames': frames, 'video_seconds': float(v['duration']), 'audio_seconds': float(a['duration']),
            'color': [v.get('color_range'), v.get('color_space')], 'bytes': path.stat().st_size}


def picture(path, name, at):
    target = OUT / f'{name}.png'
    run('ffmpeg', '-nostdin', '-v', 'error', '-y', '-ss', at, '-i', path, '-frames:v', '1', '-vf', 'scale=360:-2', target)
    return target.name


class Studio(App):
    def video(self, resolution, fps, variant='horizontal'):
        self.call('configure_video', video={'version': 1, 'resolution': resolution, 'fps': fps, 'coordinate_space': 'design960'})
        self.call('set_variant', variant=variant)
        self.wait(lambda s: not s['issues'], 20)

    def layer(self, scene, name, color, order, **rect):
        """The same rectangle in both layouts. Returns the layer id."""
        self.call('add_source', scene_id=scene, name=name, source={'kind': 'overlay', 'color': color})
        graph = self.state()['project']['graph']
        layer = next(s for s in graph['scenes'] if s['id'] == scene)['layers'][-1]['id']
        for variant in ('horizontal', 'vertical'):
            self.call('set_transform', scene_id=scene, layer_id=layer, variant=variant,
                      transform={**rect, 'order': order, 'visible': True})
        return layer

    def scene(self, scene):
        self.call('select_scene', scene_id=scene)

    def replay(self, seconds):
        """Fills the buffer with a black scene and a mute every few seconds."""
        self.profile(bitrate=8000)
        self.call('configure_replay_buffer', duration_seconds=seconds, memory_limit_mb=512)
        self.call('start_replay_buffer')
        self.wait(lambda s: s['outputs']['replay_buffer']['phase'] == 'active', 15)
        tone = self.call('audio_mixer')['audio_mixer']['store']['inputs'][0]['id']
        end = time.monotonic() + seconds + 3
        while time.monotonic() < end:
            time.sleep(3)
            for on in (True, False):
                self.call('set_audio_mute', input_id=tone, muted=on)
                self.scene(self.black if on else self.main)
                time.sleep(.4)
        return end

    def save(self):
        self.call('save_replay')
        slot = self.wait(lambda s: s['outputs']['replay_buffer']['last_save']['phase'] != 'saving')['outputs']['replay_buffer']
        assert slot['last_save']['phase'] == 'completed', slot['last_save']
        return pathlib.Path(slot['last_save']['path'])

    def clips(self):
        return self.call('clips')['clips']

    def ready(self, field='job', after=0, timeout=90):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            state = self.clips()[field]
            if state and state['sequence'] > after and state['phase'] != 'running':
                return state
            time.sleep(.1)
        raise AssertionError(state)

    def clip(self, source, framing, **span):
        started = time.monotonic()
        after = (self.clips()['job'] or {'sequence': 0})['sequence']
        self.call('create_clip', recording_id=source.name, framing=framing, **span)
        job = self.ready(after=after)
        assert job['phase'] == 'completed', job
        return job, round(time.monotonic() - started, 2)


def prepare(app):
    """A blue rectangle stands in for the camera; an almost empty scene is the event."""
    graph = app.state()['project']['graph']
    app.main = graph['active_scene']
    known = {s['id'] for s in graph['scenes']}
    camera = app.layer(app.main, 'Cámara de prueba', 0x3d7bff, 4, **CAMERA)
    app.call('create_scene', name='Negro')
    app.black = next(s['id'] for s in app.state()['project']['graph']['scenes'] if s['id'] not in known)
    # An empty scene cannot go on air; this one has a dot in one corner.
    app.layer(app.black, 'Punto', 0x000000, 1, x=2, y=2, width=8, height=2)
    app.scene(app.main)
    return camera


def measure(source, job, wall, fps, events, name):
    path = RECORDINGS / job['output_id']
    done = job['result']
    seconds = (done['end_ms'] - done['start_ms']) / 1000
    with ThreadPoolExecutor(2) as pool:
        media, own = pool.submit(check, path, seconds, fps), pool.submit(edges, path)
    return {'file': path.name, 'range_s': [done['start_ms'] / 1000, done['end_ms'] / 1000], **media.result(),
            'encoder': done['encoder'], 'worker_seconds': done['elapsed_ms'] / 1000, 'wall_seconds': wall,
            'shift_ms': shifts(events, own.result(), done['start_ms'] / 1000, seconds), 'picture': picture(path, name, own.result()['video'][0] + 1.5)}   # after the black scene, not in it


def horizontal(app):
    """1080p60 in 16:9: every framing, a chosen range, preview and cancel."""
    app.video('full_hd1080', 60)
    camera = prepare(app)
    app.replay(35)
    source = app.save()
    app.call('stop_replay_buffer')
    before = sha(source)
    framings = {
        'center': {'preset': 'center_crop'},
        'camera': {'preset': 'follow_layer', 'layer_id': camera},
        'stacked': {'preset': 'stacked', 'top': {'area': 'layer', 'layer_id': camera}, 'bottom': {'area': 'center'}},
        'stacked-full': {'preset': 'stacked', 'top': {'area': 'full'}, 'bottom': {'area': 'full'}},
    }
    jobs = {name: app.clip(source, framing) for name, framing in framings.items()}
    jobs['range'] = app.clip(source, framings['center'], start_ms=5250, end_ms=12750)
    # The preview must show what the clip shows at the same moment.
    app.call('preview_clip', recording_id=source.name, framing=framings['stacked'], at_ms=jobs['stacked'][0]['result']['start_ms'] + 2000)
    preview = app.ready('preview')
    assert preview['phase'] == 'completed', preview
    (OUT / 'preview.png').write_bytes(pathlib.Path(preview['path']).read_bytes())
    # Cancel half way.
    names = sorted(p.name for p in RECORDINGS.iterdir())
    app.call('create_clip', recording_id=source.name, framing=framings['stacked'])
    while (progress := app.clips()['job']['progress_percent']) < 25:
        time.sleep(.02)
    partial = [p.name for p in RECORDINGS.iterdir() if p.name.startswith('.')]
    app.call('cancel_clip')
    asked = time.monotonic()
    cancelled = app.ready()
    cancel = {'at_percent': progress, 'partial_while_running': partial, 'phase': cancelled['phase'],
              'seconds': round(time.monotonic() - asked, 2)}
    assert cancelled['phase'] == 'cancelled' and partial, cancelled
    assert sorted(p.name for p in RECORDINGS.iterdir()) == names, 'the cancelled clip left a file'
    assert 'clip-worker' not in run('ps', '-axo', 'ppid=,command=').stdout.decode().replace(str(app.process.pid), '#').split('#')[-1]
    refused = {}
    for code, args in {
            'CLIP_LAYER_MISSING': {'framing': {'preset': 'follow_layer', 'layer_id': 'gone'}},
            'CLIP_RANGE_INVALID': {'framing': framings['center'], 'start_ms': 90000, 'end_ms': 95000}}.items():
        after = app.clips()['job']['sequence']
        app.call('create_clip', recording_id=source.name, **args)
        job = app.ready(after=after)
        assert job['error']['code'] == code, job
        refused[code] = job['phase']
    assert sorted(p.name for p in RECORDINGS.iterdir()) == names and sha(source) == before
    app.call('refresh_recordings')
    time.sleep(1.5)
    items = {i['id']: i for i in app.call('recordings')['recordings']['items']}
    assert items[jobs['center'][0]['output_id']]['clip'] and not items[source.name]['clip']
    events = edges(source)
    with ThreadPoolExecutor(3) as pool:
        media = {name: pool.submit(measure, source, *job, 60, events, 'horizontal-' + name) for name, job in jobs.items()}
    return {'source': {'file': source.name, **jobs['center'][0]['source'], 'picture': picture(source, 'horizontal-source', 7), 'unchanged': True},
            'clips': {name: value.result() for name, value in media.items()}, 'cancel': cancel, 'refused': refused}


def vertical(app):
    """A 9:16 production at 30 fps is only trimmed, whatever the framing."""
    app.video('full_hd1080', 30, 'vertical')
    camera = prepare(app)
    app.replay(12)
    source = app.save()
    app.call('stop_replay_buffer')
    job, wall = app.clip(source, {'preset': 'follow_layer', 'layer_id': camera})
    assert job['source']['vertical'], job
    return {'source': {'file': source.name, **job['source'], 'picture': picture(source, 'vertical-source', job['result']['start_ms'] / 1000 + 2)},
            'clip': measure(source, job, wall, 30, edges(source), 'vertical')}


def quick(app):
    """One action: save the replay and make the clip with the last framing."""
    app.video('legacy540', 30)
    camera = prepare(app)
    framing = {'preset': 'follow_layer', 'layer_id': camera}
    refused = app.call('save_replay_clip', expect=False)['error']['code']
    app.call('set_clip_framing', framing=framing)
    app.replay(10)
    known = set(RECORDINGS.iterdir())
    started = time.monotonic()
    app.call('save_replay_clip')
    job = app.ready()
    wall = round(time.monotonic() - started, 2)
    assert job['phase'] == 'completed' and job['framing'] == framing, job
    new = sorted(p.name for p in set(RECORDINGS.iterdir()) - known)
    assert new == sorted([job['recording_id'], job['output_id']]), new
    source = RECORDINGS / job['recording_id']
    # Two more in a row: the second waits for the first and both exist.
    for _ in range(2):
        app.call('save_replay_clip')
        app.wait(lambda s: s['outputs']['replay_buffer']['last_save']['phase'] == 'completed')
        while app.clips()['replay_pending']:
            time.sleep(.05)
    last = app.ready(after=job['sequence'] + 1)
    assert last['phase'] == 'completed' and len(set(RECORDINGS.iterdir()) - known) == 6
    result = {'refused_without_buffer': refused, 'new_files': new,
              'clip': measure(source, job, wall, 30, edges(source), 'quick')}
    # Closing in the middle of a clip leaves nothing half written.
    app.call('create_clip', recording_id=source.name, framing=framing)
    names = {p.name for p in RECORDINGS.iterdir() if not p.name.startswith('.')}
    started = time.monotonic()
    app.quit()
    left = {p.name for p in RECORDINGS.iterdir()}
    assert left == names, left ^ names
    result['quit_seconds'] = round(time.monotonic() - started, 2)
    return result


def live(app):
    """What a clip costs a 1080p60 recording that is running at the same time."""
    app.video('full_hd1080', 60)
    camera = prepare(app)
    app.profile(bitrate=8000)
    app.start()
    time.sleep(14)
    source = pathlib.Path(app.slot()['path'])
    refused = app.call('create_clip', expect=False, recording_id=source.name, framing={'preset': 'center_crop'})['error']['code']
    app.finish()
    framing = {'preset': 'stacked', 'top': {'area': 'layer', 'layer_id': camera}, 'bottom': {'area': 'center'}}
    result = {'refused_while_recording': refused}
    for name in ('alone', 'with_clips'):
        path = app.start()['path']
        before, clips = app.state()['stats'], []
        end = time.monotonic() + 14
        while time.monotonic() < end:
            if name == 'with_clips':
                clips.append(app.clip(source, framing)[0]['result'])
            else:
                time.sleep(1)
        state = app.state()
        app.finish()
        media = formats.decode(path, 'h264', 'aac')
        result[name] = {'frames': media['video_frames'], 'largest_gap_ms': media['largest_gap_ms'],
                        'stats_before': before, 'stats_after': state['stats'], 'slot': state['outputs']['recording']['stats'],
                        'clips': clips}
    return result


if __name__ == '__main__':
    OUT.mkdir(parents=True, exist_ok=True)
    for group in sys.argv[1:]:
        app = Studio()
        try:
            result = globals()[group](app)
            if app.process.poll() is None:
                app.quit()
        except BaseException:
            app.kill()
            raise
        app.forget()
        (OUT / f'{group}.json').write_text(json.dumps(result, indent=2, ensure_ascii=False) + '\n')
        print(json.dumps(result, indent=1, ensure_ascii=False))
