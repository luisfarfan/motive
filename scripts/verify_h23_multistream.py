#!/usr/bin/env python3
"""H23: real simultaneous streams to receivers on this Mac, decoded in full.

Starts one development owner from this checkout (data and socket under ./var)
and drives it through its control socket. Every receiver listens on 127.0.0.1
and is started here: ffmpeg for RTMP, the pinned libsrt and libdatachannel for
SRT and WHIP. Only processes started here are stopped, by pid. No outside
server, key or approved destination is involved. Media stays in the ignored
output directory.

  verify_h23_multistream.py --output var/evidence/X soak [--seconds 180]
  verify_h23_multistream.py --output var/evidence/X kill separate cpu protocol
"""
import argparse
import json
import pathlib
import statistics
import subprocess
import time

from h23_receivers import SrtReceiver, WhipReceiver, free_port
from h7_support import profile
from verify_h23_formats import decode
from verify_h23_video_filters import Owner, ROOT

FPS = 30
Owner.REPEATABLE = Owner.REPEATABLE | {'multistream', 'preflight_multistream'}


class RtmpReceiver:
    """One ffmpeg process that accepts one publisher and stores it untouched."""
    transport = 'rtmp'

    def __init__(self, path):
        self.path, self.port = pathlib.Path(path), free_port()
        self.log = self.path.with_suffix('.log').open('w')
        self.process = subprocess.Popen(['ffmpeg', '-nostdin', '-y', '-v', 'error', '-listen', '1', '-i',
                                         f'rtmp://127.0.0.1:{self.port}/live', '-c', 'copy', str(self.path)], stderr=self.log)
        time.sleep(.7)

    def kill(self):
        self.process.kill()   # only the pid started above
        self.process.wait()

    def close(self):
        try:
            self.process.wait(timeout=15)
            return True
        except subprocess.TimeoutExpired:
            self.kill()
            return False


def receiver(kind, path):
    if kind == 'rtmp':
        return RtmpReceiver(path.with_suffix('.flv'))
    made = SrtReceiver(path.with_suffix('.ts')) if kind == 'srt' else WhipReceiver(path.with_suffix('.mkv'))
    made.transport = kind
    return made


def key(r):
    return f'local:{r.transport}:{r.port}'


def cpu(pid):
    seconds = 0.
    for part in subprocess.run(['ps', '-p', str(pid), '-o', 'time='], capture_output=True, text=True).stdout.strip().split(':'):
        seconds = seconds * 60 + float(part or 0)
    return seconds


def encoder_services():
    """VideoToolbox encodes in its own system process, shared by the whole Mac."""
    listing = subprocess.run(['ps', '-axo', 'pid=,comm='], capture_output=True, text=True).stdout
    return [int(line.split()[0]) for line in listing.splitlines() if 'VTEncoderXPCService' in line]


class Run:
    def __init__(self, out):
        self.out, self.owner = out, Owner(out)
        self.call = self.owner.call
        self.call('select_audio', id='tone')
        self.wait(lambda s: not s['issues'], 30)

    def state(self):
        return self.call('status', record=False)['state']

    def wait(self, predicate, timeout):
        deadline = time.monotonic() + timeout
        while True:
            state = self.state()
            if predicate(state):
                return state
            assert time.monotonic() < deadline, json.dumps(state['outputs'])[:3000]
            time.sleep(.2)

    def profile(self, name, encoder='auto', bitrate=2500):
        value = {**profile(name, encoder, bitrate), 'video_codec': 'h264', 'container': 'mkv'}
        self.call('upsert_output_profile', profile=value)
        return name

    def select(self, receivers, profiles=None):
        profiles = profiles or [None] * len(receivers)
        self.call('select_multistream', destinations=[
            {'destination': {'kind': 'local', 'transport': r.transport, 'port': r.port}, 'profile_id': p}
            for r, p in zip(receivers, profiles)])

    def multi(self):
        value = self.call('multistream', record=False)['multistream']
        return {**value, 'by_key': {d['key']: d for d in value['destinations']}}

    def all_active(self, total, timeout=20):
        self.wait(lambda s: sum(d['phase'] == 'active' for d in s['outputs']['multistream']['destinations']) == total, timeout)
        return self.multi()

    def idle(self, timeout=30):
        return self.wait(lambda s: not s['output_lifecycle']['native_busy'], timeout)

    def record(self):
        self.call('start_output', target='recording')
        return self.wait(lambda s: s['outputs']['recording']['phase'] == 'active', 15)['outputs']['recording']['path']

    def stop_recording(self):
        self.call('stop_output_target', target='recording')
        slot = self.wait(lambda s: not s['outputs']['recording']['native_busy'], 30)['outputs']['recording']
        assert slot['failure'] is None, slot['failure']
        return slot


def media(path, audio, sent=None):
    result = decode(path, 'h264', audio)
    if sent:
        result.update(frames_sent=sent['stats']['output_frames'], frames_dropped=sent['stats']['output_dropped_frames'],
                      reported_ms=sent['active_duration_ms'],
                      frame_difference=result['video_frames'] - sent['stats']['output_frames'])
    return result


AUDIO = {'rtmp': 'aac', 'srt': 'aac', 'whip': 'opus'}


def soak(run, seconds):
    """Three protocols and a recording together; every file decodes in full."""
    receivers = [receiver(kind, run.out / f'soak-{kind}') for kind in ('rtmp', 'srt', 'whip')]
    recording = run.record()
    run.select(receivers)
    preflight = run.call('preflight_multistream')
    assert preflight['ready'] and not preflight['confirmation_required'], preflight
    assert len(preflight['plan']['video_encoders']) == 1, preflight['plan']
    run.call('start_multistream')
    first = run.all_active(3)
    assert first['video_encoders_running'] == 1 and first['audio_encoders_running'] == 2, first
    assert len({d['video_encoder']['id'] for d in first['destinations']}) == 1
    levels, begin = {}, time.monotonic()
    while time.monotonic() - begin < seconds:
        time.sleep(2)
        for name, d in run.multi()['by_key'].items():
            assert d['phase'] == 'active', d
            levels.setdefault(name, []).append((d['health']['level'], d['health']['sent_kbps']))
    run.call('stop_multistream')
    run.wait(lambda s: not s['outputs']['multistream']['native_busy'], 30)
    final = run.multi()['by_key']
    slot = run.stop_recording()
    result = {'seconds': seconds, 'video_encoders': 1, 'audio_encoders': 2, 'streams': {}}
    for r in receivers:
        assert r.close(), f'{r.transport} receiver did not see the end'
        sent = final[key(r)]
        assert sent['failure'] is None, sent
        rates = [k for _, k in levels[key(r)] if k is not None]
        result['streams'][r.transport] = {**media(r.path, AUDIO[r.transport], sent),
                                          'health_levels': sorted({l for l, _ in levels[key(r)]}),
                                          'sent_kbps_median': statistics.median(rates)}
    result['recording'] = media(recording, 'aac', slot)
    result['stats_total_frames_skipped'] = run.state()['stats'].get('skipped_frames')
    for name, m in [*result['streams'].items(), ('recording', result['recording'])]:
        assert not m['decode_errors'] and abs(m['frame_difference']) <= 3, (name, m)
    counts = [m['video_frames'] for m in result['streams'].values()]
    result['spread_between_streams'] = max(counts) - min(counts)
    return result


def kill(run, _):
    """One receiver dies. The rest goes on, nothing restarts, and it can rejoin."""
    receivers = [receiver(kind, run.out / f'kill-{kind}') for kind in ('rtmp', 'srt', 'whip')]
    victim, others = receivers[0], receivers[1:]
    recording = run.record()
    run.select(receivers)
    run.call('start_multistream')
    run.all_active(3)
    time.sleep(12)
    victim.kill()
    killed = time.monotonic()
    state = run.wait(lambda s: any(d['recovery_required'] and not d['native_busy'] for d in s['outputs']['multistream']['destinations']), 30)
    detected = round(time.monotonic() - killed, 2)
    failed = {d['key']: d for d in state['outputs']['multistream']['destinations']}[key(victim)]
    time.sleep(8)
    now = run.multi()['by_key']
    assert now[key(victim)]['phase'] == 'error' and now[key(victim)]['attempt_id'] == 1, now[key(victim)]
    assert all(now[key(r)]['phase'] == 'active' for r in others), now
    assert run.state()['outputs']['recording']['phase'] == 'active'
    refused = run.call('start_multistream', allow_error=True)['error']['code']
    assert refused == 'RECOVERY_REQUIRED', refused
    # Explicit recovery and a new receiver on a new port, while the rest is live.
    run.call('recover_multistream_destination', destination=key(victim))
    back = receiver('rtmp', run.out / 'kill-rejoined')
    run.select([back, *others])
    run.call('start_multistream')
    joined = run.all_active(3)
    assert joined['video_encoders_running'] == 1, joined
    time.sleep(8)
    # Stopping one on purpose leaves the others too.
    run.call('stop_multistream_destination', destination=key(back))
    run.wait(lambda s: any(d['key'] == key(back) and d['phase'] == 'idle' for d in s['outputs']['multistream']['destinations']), 20)
    time.sleep(4)
    now = run.multi()['by_key']
    assert all(now[key(r)]['phase'] == 'active' for r in others), now
    rejoined = now[key(back)]
    run.call('stop_multistream')
    run.wait(lambda s: not s['outputs']['multistream']['native_busy'], 30)
    final, slot = run.multi()['by_key'], run.stop_recording()
    result = {'failure': failed['failure'], 'detected_after_seconds': detected, 'restart_refused': refused, 'intact': {}}
    assert back.close()
    result['rejoined'] = media(back.path, 'aac', rejoined)
    for r in others:
        assert r.close()
        result['intact'][r.transport] = media(r.path, AUDIO[r.transport], final[key(r)])
    result['intact']['recording'] = media(recording, 'aac', slot)
    for name, m in [*result['intact'].items(), ('rejoined', result['rejoined'])]:
        assert not m['decode_errors'] and abs(m['frame_difference']) <= 3, (name, m)
    return result


def separate(run, _):
    """A lower bitrate needs its own encoder, announced before and used after."""
    low = run.profile('h23-low', bitrate=900)
    receivers = [receiver('rtmp', run.out / f'separate-{n}') for n in ('a', 'b', 'low')]
    run.select(receivers, [None, None, low])
    plan = run.call('preflight_multistream')['plan']
    assert len(plan['video_encoders']) == 2 and plan['extra_video_encoders'] == 1, plan
    assert plan['warnings'][0]['code'] == 'EXTRA_VIDEO_ENCODERS', plan
    run.call('start_multistream')
    running = run.all_active(3)
    assert (running['video_encoders_running'], running['audio_encoders_running']) == (2, 1), running
    time.sleep(12)
    run.call('stop_multistream')
    run.idle()
    final, result = run.multi()['by_key'], {'warning': plan['warnings'][0]['message'], 'streams': {}}
    for name, r in zip(('a', 'b', 'low'), receivers):
        assert r.close()
        m = media(r.path, 'aac', final[key(r)])
        m['media_kbps'] = round(m['bytes'] * 8 / m['video_seconds'] / 1000)
        assert not m['decode_errors'] and abs(m['frame_difference']) <= 3, m
        result['streams'][name] = m
    assert result['streams']['low']['media_kbps'] < .7 * result['streams']['a']['media_kbps'], result
    return result


def protocol(run, _):
    """Rules that need a live owner but no media."""
    result = {}
    def refused(op, **args):
        return run.call(op, allow_error=True, **args)['error']['code']
    local = lambda port, transport='rtmp': {'destination': {'kind': 'local', 'transport': transport, 'port': port}, 'profile_id': None}
    outside = {'destination': {'kind': 'approved', 'id': 'nobody'}, 'profile_id': None}
    result['nothing_selected'] = refused('start_multistream')
    result['unknown_destination'] = refused('select_multistream', destinations=[outside])
    result['five'] = refused('select_multistream', destinations=[local(20000 + i) for i in range(5)])
    result['repeated'] = refused('select_multistream', destinations=[local(20000), local(20000)])
    r = receiver('rtmp', run.out / 'protocol-rtmp')
    run.select([r])
    run.call('start_multistream')
    run.all_active(1)
    result['single_stream_meanwhile'] = refused('start_output', target='streaming')
    result['change_video_meanwhile'] = refused('set_variant', variant='vertical')
    result['drop_running'] = refused('select_multistream', destinations=[])
    # Nobody listens on the second one: it fails alone.
    dead = local(free_port())
    run.call('select_multistream', destinations=[local(r.port), dead])
    run.call('start_multistream')
    state = run.wait(lambda s: any(d['recovery_required'] and not d['native_busy'] for d in s['outputs']['multistream']['destinations']), 30)
    by_phase = {d['key']: d for d in state['outputs']['multistream']['destinations']}
    assert by_phase[key(r)]['phase'] == 'active', by_phase
    result['no_listener'] = by_phase[f"local:rtmp:{dead['destination']['port']}"]['failure']
    run.call('cancel_all_outputs')
    run.idle()
    assert r.close()
    expected = {'nothing_selected': 'MULTISTREAM_NOTHING_TO_START', 'unknown_destination': 'DESTINATION_UNAVAILABLE',
                'five': 'MULTISTREAM_LIMIT', 'repeated': 'DUPLICATE_DESTINATION', 'single_stream_meanwhile': 'OUTPUT_BUSY',
                'change_video_meanwhile': 'OUTPUT_BUSY', 'drop_running': 'OUTPUT_BUSY'}
    assert {k: result[k] for k in expected} == expected, result
    return result


def cpu_cost(run, seconds):
    """CPU of this app and of the system encoder with 0..3 destinations."""
    seconds = min(seconds, 20)
    low = [run.profile('h23-cpu-b', bitrate=2000), run.profile('h23-cpu-c', bitrate=1500)]
    soft = [run.profile('h23-soft-a', 'x264', 2500), run.profile('h23-soft-b', 'x264', 2000), run.profile('h23-soft-c', 'x264', 1500)]
    cases = [('none', []), ('shared-1', [None]), ('shared-2', [None] * 2), ('shared-3', [None] * 3),
             ('separate-2', [None, low[0]]), ('separate-3', [None, *low]),
             ('x264-shared-3', [soft[0]] * 3), ('x264-separate-3', soft)]
    result = {'seconds_per_case': seconds, 'video': {k: run.state()['video'][k] for k in ('width', 'height', 'fps')}, 'cases': {}}
    for round_index in range(2):   # twice, in opposite order, to expose drift
        for name, profiles in cases if round_index == 0 else cases[::-1]:
            receivers = [receiver('rtmp', run.out / f'cpu-{name}-{round_index}-{i}') for i in range(len(profiles))]
            encoders = 0
            if receivers:
                run.select(receivers, profiles)
                run.call('start_multistream')
                encoders = run.all_active(len(receivers))['video_encoders_running']
            time.sleep(2)
            services = encoder_services()
            before, service_before, start = cpu(run.owner.pid), {p: cpu(p) for p in services}, time.monotonic()
            time.sleep(seconds)
            elapsed = time.monotonic() - start
            own = 100 * (cpu(run.owner.pid) - before) / elapsed
            system = 100 * sum(cpu(p) - service_before[p] for p in services) / elapsed
            if receivers:
                run.call('stop_multistream')
                run.idle()
                assert all([r.close() for r in receivers])
                for r in receivers:
                    r.path.unlink()
            case = result['cases'].setdefault(name, {'video_encoders': encoders, 'app_percent': [], 'encoder_service_percent': []})
            case['app_percent'].append(round(own, 1))
            case['encoder_service_percent'].append(round(system, 1))
            print(name, case, flush=True)
    return result


GROUPS = {'soak': soak, 'kill': kill, 'separate': separate, 'cpu': cpu_cost, 'protocol': protocol}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--output', required=True, type=pathlib.Path)
    parser.add_argument('--seconds', type=int, default=180, help='length of the soak; at most 20 per CPU case')
    parser.add_argument('groups', nargs='+', choices=GROUPS)
    args = parser.parse_args()
    out = args.output.absolute()
    out.mkdir(parents=True, exist_ok=False)
    commit = subprocess.run(['git', 'rev-parse', '--short', 'HEAD'], cwd=ROOT, capture_output=True, text=True).stdout.strip()
    report = {'status': 'FAIL', 'commit': commit, 'groups': {}}
    run = None
    try:
        run = Run(out)
        for name in args.groups:
            report['groups'][name] = GROUPS[name](run, args.seconds)
            print('PASS', name, json.dumps(report['groups'][name], ensure_ascii=False), flush=True)
        report['status'] = 'PASS'
    finally:
        if run:
            report['owner_exit_code'] = run.owner.stop()
        (out / 'report.json').write_text(json.dumps(report, indent=2, ensure_ascii=False))
        print(report['status'], out / 'report.json')


if __name__ == '__main__':
    main()
