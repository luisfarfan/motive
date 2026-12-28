#!/usr/bin/env python3
"""H23 evidence: real recordings and loopback streams, decoded in full.

Starts this checkout's own target/Motive.app, records or streams the built-in
pattern and test tone, and stops that one process by pid. Results and media stay
in var/evidence/h23 (ignored by git). Usage: verify_h23_formats.py GROUP...
"""
import json
import math
import os
import pathlib
import signal
import struct
import subprocess
import sys
import time

from h7_support import Client, ROOT, profile
from h23_receivers import SrtReceiver, WhipReceiver, free_port

APP = ROOT / 'target/Motive.app/Contents/MacOS/motive'
DATA = ROOT / 'var'
OUT = DATA / 'evidence/h23'
FPS = 30


def run(*command):
    return subprocess.run([str(x) for x in command], capture_output=True, check=True)


def decode(path, video, audio):
    """Container, codecs, exact frame count, both durations, and real content."""
    data = json.loads(run('ffprobe', '-v', 'error', '-count_frames', '-show_streams', '-show_format', '-of', 'json', path).stdout)
    v = next(s for s in data['streams'] if s['codec_type'] == 'video')
    a = next(s for s in data['streams'] if s['codec_type'] == 'audio')
    assert (v['codec_name'], a['codec_name']) == (video, audio), (v['codec_name'], a['codec_name'])
    assert a['sample_rate'] == '48000' and a['channels'] == 2, a
    full = subprocess.run(['ffmpeg', '-nostdin', '-v', 'error', '-i', str(path), '-f', 'null', '-'], capture_output=True, text=True)
    assert full.returncode == 0, full.stderr
    times = [float(x) for x in run('ffprobe', '-v', 'error', '-select_streams', 'v', '-show_entries', 'packet=pts_time',
                                   '-of', 'default=nk=1:nw=1', path).stdout.split()]
    times.sort()
    pcm = run('ffmpeg', '-nostdin', '-v', 'error', '-i', path, '-vn', '-ac', '1', '-ar', '48000', '-f', 'f32le', '-').stdout
    samples = struct.unpack(f'<{len(pcm) // 4}f', pcm)
    rms = math.sqrt(sum(x * x for x in samples) / len(samples))
    image = run('ffmpeg', '-nostdin', '-v', 'error', '-ss', '1', '-i', path, '-frames:v', '1', '-pix_fmt', 'gray', '-f', 'rawvideo', '-').stdout
    spread = max(image) - min(image)
    assert rms > .02 and spread > 100, ('silence or blank picture', rms, spread)
    return {'format': data['format']['format_name'], 'video': v['codec_name'], 'tag': v.get('codec_tag_string'),
            'profile': v.get('profile'), 'size': [v['width'], v['height']], 'audio': a['codec_name'],
            'video_frames': int(v['nb_read_frames']), 'video_seconds': round(times[-1] - times[0] + 1 / FPS, 3),
            'largest_gap_ms': round(1000 * max(b - a for a, b in zip(times, times[1:])), 1),
            'audio_seconds': round(len(samples) / 48000, 3), 'tone_rms': round(rms, 4),
            'bytes': pathlib.Path(path).stat().st_size, 'decode_errors': full.stderr.strip()}


class App:
    def __init__(self):
        listing = run('ps', '-axo', 'pid=,command=').stdout.decode()
        assert str(APP) not in listing, 'This checkout already runs a Motive'
        assert not (DATA / 'run/motive.sock').exists(), 'Stale control socket'
        self.log = (OUT / 'app.log').open('a')
        self.process = subprocess.Popen([str(APP)], stdout=self.log, stderr=self.log, start_new_session=True)
        try:
            # A busy machine may take a while to compile shaders and answer.
            for _ in range(40):
                time.sleep(1)
                assert self.process.poll() is None, 'Motive exited while starting'
                answer = subprocess.run([str(APP), 'ctl', '{"op":"status"}'], capture_output=True, text=True)
                if answer.returncode == 0:
                    break
            assert json.loads(answer.stdout)['state']['pid'] == self.process.pid, 'Another Motive answered'
            self.client = Client()
            self.client.call('select_audio', id='tone')
            self.client.wait(lambda s: not s['issues'], 20)
        except BaseException:
            self.process.kill()
            self.forget()
            raise

    def forget(self):
        """Motive never unlinks a stale socket by itself. This one was ours."""
        self.process.wait()
        (DATA / 'run/motive.sock').unlink(missing_ok=True)

    def __getattr__(self, name):
        return getattr(self.client, name)

    def profile(self, target='recording', codec='h264', container='mkv', encoder='auto', bitrate=2500):
        value = {**profile('h23-' + target, encoder, bitrate), 'video_codec': codec, 'container': container}
        self.call('upsert_output_profile', profile=value)
        self.call('select_output_profile', target=target, profile_id=value['id'])

    def slot(self, target='recording'):
        return self.state()['outputs'][target]

    def start(self, target='recording'):
        self.call('start_output', target=target)
        return self.wait(lambda s: s['outputs'][target]['phase'] == 'active', 15)['outputs'][target]

    def finish(self, target='recording'):
        begin = time.monotonic()
        self.call('stop_output_target', target=target)
        slot = self.wait(lambda s: not s['outputs'][target]['native_busy'], 20)['outputs'][target]
        assert slot['failure'] is None, slot['failure']
        slot['stop_seconds'] = round(time.monotonic() - begin, 2)
        return slot

    def remuxed(self):
        for _ in range(150):
            state = self.call('recordings')['recordings']['remux']
            if state['phase'] != 'running':
                return state
            time.sleep(.1)
        raise AssertionError(state)

    def quit(self):
        self.call('request_shutdown')
        self.client.close()
        self.process.wait(timeout=20)

    def kill(self):
        """A crash: neither Motive nor its muxer gets to finish a file."""
        children = run('ps', '-axo', 'pid=,ppid=').stdout.decode().split('\n')
        own = [int(x.split()[0]) for x in children if x.split()[1:] == [str(self.process.pid)]]
        for pid in [self.process.pid, *own]:
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        self.forget()
        self.client.p.kill()


def summary(slot):
    return {'reported_ms': slot['active_duration_ms'], 'encoder': slot['encoding']['selected_id'],
            'hardware': slot['encoding']['selected_hardware'], 'frames_dropped': slot['stats'].get('dropped'),
            'stop_seconds': slot['stop_seconds'], 'stats': slot['stats']}


def recordings(app):
    result = {}
    for codec in ('h264', 'hevc', 'av1'):
        for container in ('mkv', 'hybrid_mp4', 'hybrid_mov', 'mp4', 'mov'):
            if codec == 'av1' and container.endswith('mov'):
                continue
            app.profile(codec=codec, container=container)
            path = app.start()['path']
            time.sleep(3)
            slot = app.finish()
            result[f'{codec}/{container}'] = {'path': pathlib.Path(path).name, **decode(path, codec, 'aac'), **summary(slot)}
    return result


def pause(app):
    """Two pauses in a recording, beside a stream that must never notice."""
    receiver = SrtReceiver(OUT / 'pause-stream.ts')
    app.profile('streaming')
    app.profile(container='hybrid_mp4')
    app.call('configure_stream', endpoint={'transport': 'srt', 'port': receiver.port})
    app.start('streaming')
    # Without pauses, the reported time already exceeds the file by a constant:
    # the first keyframe comes after "started" and the stop drops the tail.
    control = app.start()['path']
    time.sleep(3)
    offset = app.finish()['active_duration_ms'] / 1000 - decode(control, 'h264', 'aac')['video_seconds']
    path = app.start()['path']
    clock, unpaused = time.monotonic(), 0
    for keep, hold in ((2, 3), (2, 2), (2, 0)):
        time.sleep(keep)
        if hold:
            app.call('pause_output_target', target='recording')
            unpaused += time.monotonic() - clock
            before = app.slot()
            time.sleep(hold)
            after = app.slot()
            assert after['paused'] and after['phase'] == 'active' and after['native_busy'], after
            assert after['active_duration_ms'] == before['active_duration_ms'], 'media time ran while paused'
            app.call('pause_output_target', target='recording')  # idempotent
            app.call('resume_output_target', target='recording')
            clock = time.monotonic()
            assert not app.slot()['paused']
    refused = app.call('pause_output_target', expect=False, target='streaming')['error']
    assert app.slot('streaming')['phase'] == 'active' and not app.slot('streaming')['paused']
    slot = app.finish()
    unpaused += time.monotonic() - clock - slot['stop_seconds']
    stream = app.finish('streaming')
    assert receiver.close()
    media = decode(path, 'h264', 'aac')
    difference = slot['active_duration_ms'] / 1000 - media['video_seconds']
    assert abs(media['video_seconds'] - unpaused) < .3, (media, unpaused)
    assert 0 < offset < .3 and abs(difference - offset) < .1, (media, slot['active_duration_ms'], offset)
    assert media['largest_gap_ms'] < 50, media
    streamed = decode(receiver.path, 'h264', 'aac')
    assert streamed['largest_gap_ms'] < 50, streamed
    return {'path': pathlib.Path(path).name, 'unpaused_seconds': round(unpaused, 3), 'paused_ms': slot['paused_duration_ms'],
            'reported_minus_file': round(difference, 3), 'same_without_pauses': round(offset, 3),
            **media, **summary(slot), 'refused': refused, 'stream': {**streamed, **summary(stream)}}


def rtmp(app):
    """HEVC over enhanced RTMP; H.264 has been covered since H8."""
    result = {}
    for codec in ('h264', 'hevc'):
        port, path = free_port(), OUT / f'rtmp-{codec}.mkv'
        server = subprocess.Popen(['ffmpeg', '-nostdin', '-y', '-v', 'error', '-listen', '1', '-i',
                                   f'rtmp://127.0.0.1:{port}/live', '-c', 'copy', str(path)])
        time.sleep(.7)
        app.profile('streaming', codec)
        app.call('configure_stream', endpoint={'transport': 'rtmp', 'port': port})
        app.start('streaming')
        time.sleep(4)
        slot = app.finish('streaming')
        server.wait(timeout=10)
        result[codec] = {**decode(path, codec, 'aac'), **summary(slot)}
    return result


def srt(app):
    result = {}
    for codec in ('h264', 'hevc'):
        receiver = SrtReceiver(OUT / f'srt-{codec}.ts')
        app.profile('streaming', codec)
        app.call('configure_stream', endpoint={'transport': 'srt', 'port': receiver.port})
        app.start('streaming')
        time.sleep(4)
        slot = app.finish('streaming')
        assert receiver.close(), 'sender never closed'
        result[codec] = {'stream_id': receiver.stream_id, 'received_bytes': receiver.bytes,
                         **decode(receiver.path, codec, 'aac'), **summary(slot)}
    # Nothing listens: the connection fails, and the slot becomes usable again.
    app.call('configure_stream', endpoint={'transport': 'srt', 'port': free_port()})
    app.call('start_output', target='streaming')
    begin = time.monotonic()
    slot = app.wait(lambda s: not s['outputs']['streaming']['native_busy'], 20)['outputs']['streaming']
    result['no_listener'] = {'seconds': round(time.monotonic() - begin, 2), 'phase': slot['phase'], 'failure': slot['failure']}
    assert slot['failure'], slot
    app.call('recover_output_target', target='streaming')
    # Cancelling while it connects waits for OBS's thread; status keeps answering.
    app.call('start_output', target='streaming')
    app.call('cancel_output_target', target='streaming')
    begin = time.monotonic()
    slowest, slot = 0, app.slot('streaming')
    while slot['native_busy']:
        call = time.monotonic()
        slot = app.slot('streaming')
        slowest = max(slowest, time.monotonic() - call)
        time.sleep(.05)
    result['cancelled'] = {'seconds': round(time.monotonic() - begin, 2), 'slowest_status_ms': round(1000 * slowest),
                           'phase': slot['phase'], 'failure': slot['failure']}
    if slot['recovery_required']:
        app.call('recover_output_target', target='streaming')
    # The receiver vanishes in the middle of a stream.
    receiver = SrtReceiver(OUT / 'srt-lost.ts')
    app.call('configure_stream', endpoint={'transport': 'srt', 'port': receiver.port})
    app.start('streaming')
    time.sleep(2)
    receiver.abort()
    begin = time.monotonic()
    slot = app.wait(lambda s: not s['outputs']['streaming']['native_busy'], 20)['outputs']['streaming']
    assert slot['failure'], slot
    result['receiver_lost'] = {'seconds': round(time.monotonic() - begin, 2), 'phase': slot['phase'], 'failure': slot['failure']}
    return result


def whip(app):
    receiver = WhipReceiver(OUT / 'whip-h264.mkv')
    app.profile('streaming', 'h264')
    app.call('configure_stream', endpoint={'transport': 'whip', 'port': receiver.port})
    app.start('streaming')
    time.sleep(5)
    slot = app.finish('streaming')
    deleted = receiver.close()
    result = {'h264': {'http_delete': deleted, 'authorization': receiver.authorization,
                       'received_frames': receiver.video_frames, 'received_audio_packets': receiver.audio_packets,
                       'received_largest_gap_ms': receiver.largest_gap_ms(),
                       **decode(receiver.path, 'h264', 'opus'), **summary(slot)}}
    app.profile('streaming', 'hevc')
    refused = app.call('start_output', expect=False, target='streaming')['error']
    assert refused['code'] == 'CODEC_PROTOCOL_UNSUPPORTED', refused
    result['hevc_refused'] = refused
    return result


def remux(app):
    result = {}
    for codec in ('h264', 'hevc', 'av1'):
        app.profile(codec=codec)
        source = pathlib.Path(app.start()['path'])
        busy = app.call('remux_recording', expect=False, recording_id=source.name)['error']['code']
        time.sleep(3)
        app.finish()
        digest = run('shasum', '-a', '256', source).stdout
        app.call('remux_recording', recording_id=source.name)
        state = app.remuxed()
        assert state['phase'] == 'completed', state
        assert run('shasum', '-a', '256', source).stdout == digest, 'the MKV changed'
        before, after = decode(source, codec, 'aac'), decode(source.with_suffix('.mp4'), codec, 'aac')
        assert before['video_frames'] == after['video_frames'], (before, after)
        app.call('remux_recording', recording_id=source.name)
        again = app.remuxed()['error']['code']
        assert (busy, again) == ('RECORDING_IN_USE', 'REMUX_OUTPUT_EXISTS'), (busy, again)
        result[codec] = {'source': source.name, 'mkv': before, 'mp4': after, 'while_recording': busy, 'repeated': again}
    return result


def av1_load(app):
    """AV1 is software here: can this Mac keep up? H.264 is the reference."""
    result = {}
    for resolution, fps in (('legacy540', 30), ('full_hd1080', 30), ('full_hd1080', 60)):
        app.call('configure_video', video={'version': 1, 'resolution': resolution, 'fps': fps, 'coordinate_space': 'design960'})
        app.wait(lambda s: not s['issues'], 20)
        for codec in ('h264', 'av1'):
            app.profile(codec=codec, bitrate=8000)
            path = app.start()['path']
            before, clock = cpu(app.process.pid), time.monotonic()
            time.sleep(6)
            used = 100 * (cpu(app.process.pid) - before) / (time.monotonic() - clock)
            slot = app.finish()
            times = [float(x) for x in run('ffprobe', '-v', 'error', '-select_streams', 'v', '-show_entries', 'packet=pts_time',
                                           '-of', 'default=nk=1:nw=1', path).stdout.split()]
            expected = round((times[-1] - times[0]) * fps) + 1
            result[f'{codec} {resolution} {fps}'] = {
                'cpu_percent': round(used), 'frames': len(times), 'expected_frames': expected,
                'largest_gap_ms': round(1000 * max(b - a for a, b in zip(times, times[1:])), 1),
                'load_average': round(os.getloadavg()[0], 1), 'stats': slot['stats'], **{k: v for k, v in summary(slot).items() if k != 'stats'}}
    app.call('configure_video', video={'version': 1, 'resolution': 'legacy540', 'fps': 30, 'coordinate_space': 'design960'})
    return result


def cpu(pid):
    seconds = 0.
    for part in run('ps', '-p', pid, '-o', 'time=').stdout.decode().strip().split(':'):
        seconds = seconds * 60 + float(part)
    return seconds


def crash(_):
    """SIGKILL during each recording. Only the plain MP4 and MOV should be lost."""
    result = {}
    for container in ('mkv', 'hybrid_mp4', 'hybrid_mov', 'mp4', 'mov'):
        app = App()
        app.profile(container=container)
        path = app.start()['path']
        time.sleep(6)
        app.kill()
        try:
            result[container] = {'playable': True, **decode(path, 'h264', 'aac')}
        except (subprocess.CalledProcessError, StopIteration, AssertionError) as failure:
            reason = getattr(failure, 'stderr', b'') or repr(failure).encode()
            result[container] = {'playable': False, 'bytes': pathlib.Path(path).stat().st_size,
                                 'reason': reason.decode().strip().splitlines()[-1][:200]}
        assert result[container]['playable'] == (container not in ('mp4', 'mov')), result[container]
    return result


GROUPS = {f.__name__: f for f in (recordings, pause, rtmp, srt, whip, remux, av1_load, crash)}

if __name__ == '__main__':
    OUT.mkdir(parents=True, exist_ok=True)
    for name in sys.argv[1:] or GROUPS:
        app = None if name == 'crash' else App()
        try:
            result = GROUPS[name](app)
            (OUT / f'{name}.json').write_text(json.dumps(result, indent=1, ensure_ascii=False))
            print(name, 'PASS')
        finally:
            if app and app.process.poll() is None:
                try:
                    app.quit()
                except Exception as failure:  # Never leave our own process behind.
                    print('forced stop:', repr(failure)[:300])
                    app.kill()
