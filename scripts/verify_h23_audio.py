#!/usr/bin/env python3
"""H23 audio processing evidence: real recordings measured with FFmpeg.

Starts this checkout's own development build, drives it only through its own
control socket, records short MKV files from the built-in fixtures (440 Hz tone
at -24 dBFS, 1 kHz pulse at -12 dBFS, 1 s on / 1 s off) and measures the AAC
track with `ffmpeg astats` plus a tone projection. No microphone, no system
audio, no monitoring: nothing here plays through a device.

The process it starts is the only one it stops. It refuses to run when the
data directory or socket would live outside this checkout.
"""
import json
import math
import os
import pathlib
import re
import shutil
import socket
import struct
import subprocess
import sys
import time

ROOT = pathlib.Path(__file__).resolve().parents[1]
EXE = ROOT / 'target/debug/motive'
SOCKET = ROOT / 'var/run/motive.sock'
OUT = ROOT / 'var/evidence/h23'
TONE_PEAK = -24.0
TONE_RMS = TONE_PEAK - 20 * math.log10(math.sqrt(2))
PULSE_PEAK = -12.0
SILENCE = -80.0


def ctl(op, expect=True, **fields):
    result = subprocess.run([str(EXE), 'ctl', json.dumps({'op': op, **fields})],
                            capture_output=True, text=True, timeout=20)
    value = json.loads(result.stdout)
    assert value['ok'] == expect, (op, fields, value)
    return value


def mixer():
    return ctl('audio_mixer')['audio_mixer']


def wait(predicate, timeout=20):
    until = time.monotonic() + timeout
    state = None
    while time.monotonic() < until:
        state = ctl('status')['state']
        if predicate(state):
            return state
        time.sleep(.2)
    raise AssertionError({'timeout': state and state.get('output')})


def launch(log):
    if SOCKET.exists():
        # A socket nobody listens on is left over from a killed run of this checkout.
        probe_socket = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            probe_socket.connect(str(SOCKET))
        except OSError:
            SOCKET.unlink()
        else:
            raise AssertionError(f'{SOCKET} is live: another instance of this checkout is running')
        finally:
            probe_socket.close()
    assert (EXE.parent / 'obs-ffmpeg-mux').exists(), 'obs-ffmpeg-mux must sit beside the executable'
    handle = open(log, 'ab')
    process = subprocess.Popen([str(EXE)], cwd=ROOT, stdout=handle, stderr=subprocess.STDOUT)
    until = time.monotonic() + 40
    while time.monotonic() < until:
        assert process.poll() is None, 'Motive exited during start'
        if SOCKET.exists():
            try:
                reply = subprocess.run([str(EXE), 'ctl', '{"op":"status"}'], capture_output=True,
                                       text=True, timeout=15)
                value = json.loads(reply.stdout)
                if value.get('ok'):
                    assert value['state']['pid'] == process.pid, 'socket answered by another process'
                    return process
            except (ValueError, subprocess.TimeoutExpired):
                pass
        time.sleep(.5)
    process.terminate()
    raise AssertionError('Motive did not answer on its own socket')


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=15)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=5)
    for _ in range(20):
        if not SOCKET.exists():
            break
        time.sleep(.1)
    if SOCKET.exists():
        SOCKET.unlink()


def clear():
    for item in mixer()['store']['inputs']:
        ctl('remove_audio_input', input_id=item['id'])


def add(name, kind, fader_db=0.0):
    store = ctl('add_audio_input', name=name, source={'kind': kind})['state']['audio_mixer']['store']
    input_id = store['inputs'][-1]['id']
    ctl('set_audio_gain', input_id=input_id, gain_db=fader_db)
    return input_id


def add_filter(input_id, **filter_spec):
    store = ctl('add_audio_filter', input_id=input_id, filter=filter_spec)['state']['audio_mixer']['store']
    chain = next(i for i in store['inputs'] if i['id'] == input_id)['processing']['filters']
    return chain[-1]['id']


def record(seconds, during=None):
    """Record `seconds`, sampling the mixer halfway. Returns path and samples."""
    time.sleep(1.2)  # detectors and the mix buffer settle before the file starts
    started = ctl('start_recording')['state']
    assert started['output'] == 'recording', started['output']
    begun = time.monotonic()
    path = started['output_path']
    events = during(begun) if during else None
    remaining = seconds - (time.monotonic() - begun)
    time.sleep(max(remaining / 2, 0))
    sample = mixer()['runtime']['inputs']
    time.sleep(max(seconds - (time.monotonic() - begun), 0))
    ctl('stop_output')
    final = wait(lambda s: s['output'] == 'idle')
    assert final['output_code'] == 0, final['output_code']
    return path, sample, events


def duration(path):
    text = subprocess.check_output(['ffprobe', '-v', 'error', '-show_entries', 'format=duration',
                                    '-of', 'csv=p=0', path], text=True)
    return float(text.strip())


def astats(path, start, end):
    """Peak and RMS per channel and overall, as FFmpeg reports them."""
    text = subprocess.run(['ffmpeg', '-nostdin', '-v', 'info', '-i', path, '-vn', '-af',
                           f'atrim=start={start}:end={end},astats=metadata=0', '-f', 'null', '-'],
                          capture_output=True, text=True, check=True).stderr
    result, section = {}, None
    for line in text.splitlines():
        if 'Parsed_astats' not in line:
            continue
        body = line.split('] ', 1)[1].strip()
        if body.startswith('Channel:'):
            section = 'ch' + body.split(':')[1].strip()
        elif body == 'Overall':
            section = 'overall'
        elif section:
            match = re.match(r'(Peak level dB|RMS level dB): (\S+)', body)
            if match:
                key = 'peak_dbfs' if match.group(1).startswith('Peak') else 'rms_dbfs'
                value = match.group(2)
                result.setdefault(section, {})[key] = -math.inf if value in ('-inf', 'nan') else float(value)
    return result


def decode(path):
    pcm = subprocess.check_output(['ffmpeg', '-nostdin', '-v', 'error', '-i', path, '-vn',
                                   '-ac', '2', '-ar', '48000', '-f', 'f32le', '-'])
    values = struct.unpack('<%df' % (len(pcm) // 4), pcm)
    return values[0::2], values[1::2]


def tone_levels(samples, freq, size=4800):
    """Hann-windowed amplitude of one frequency per 100 ms window, in dBFS peak."""
    weights = [.5 - .5 * math.cos(2 * math.pi * i / (size - 1)) for i in range(size)]
    cosine = [w * math.cos(2 * math.pi * freq * i / 48000) for i, w in enumerate(weights)]
    sine = [w * math.sin(2 * math.pi * freq * i / 48000) for i, w in enumerate(weights)]
    total = sum(weights)
    levels = []
    for offset in range(0, len(samples) - size + 1, size):
        chunk = samples[offset:offset + size]
        re_ = sum(x * w for x, w in zip(chunk, cosine))
        im = sum(x * w for x, w in zip(chunk, sine))
        levels.append(20 * math.log10(max(2 * math.hypot(re_, im) / total, 1e-9)))
    return levels


def median(values):
    ordered = sorted(values)
    return ordered[len(ordered) // 2]


def steady(path, margin_start=1.0, margin_end=.8):
    end = duration(path) - margin_end
    assert end - margin_start >= 1.5, (path, end)
    return {'window_seconds': [margin_start, round(end, 3)], **astats(path, margin_start, end)}


def probe(sample, input_id):
    runtime = next(i for i in sample if i['id'] == input_id)
    return {'applied': runtime['processing']['applied'],
            'input_peak_dbfs': runtime['levels']['input_peak_dbfs'],
            'filters': [{k: f[k] for k in ('id', 'kind', 'input_rms_dbfs', 'output_rms_dbfs',
                                           'output_peak_dbfs', 'gain_reduction_db')}
                        for f in runtime['processing']['filters']]}


def as_f32(value):
    """The store keeps f32; status widens them to f64, the file prints them short."""
    if isinstance(value, float):
        return struct.unpack('<f', struct.pack('<f', value))[0]
    if isinstance(value, list):
        return [as_f32(item) for item in value]
    if isinstance(value, dict):
        return {key: as_f32(item) for key, item in value.items()}
    return value


def close(actual, expected, tolerance):
    return abs(actual - expected) <= tolerance


def level_case(report, name, filters, expected_rms, tolerance, *, source='tone', note=None,
               setup=None, expect_silence=False):
    clear()
    input_id = add(name, source)
    for spec in filters:
        add_filter(input_id, **spec)
    if setup:
        setup(input_id)
    path, sample, _ = record(4.0)
    measured = steady(path)
    left = measured['ch1']
    entry = {'name': name, 'path': path, 'chain': filters, 'measured': measured,
             'probes': probe(sample, input_id), 'expected_rms_dbfs': expected_rms,
             'tolerance_db': tolerance, 'note': note}
    if expect_silence:
        entry['ok'] = measured['overall']['rms_dbfs'] < SILENCE and measured['overall']['peak_dbfs'] < SILENCE + 20
    elif expected_rms is None:
        entry['ok'] = entry['probes']['applied']
    else:
        entry['ok'] = entry['probes']['applied'] and close(left['rms_dbfs'], expected_rms, tolerance)
    report['cases'].append(entry)
    print(f"{'PASS' if entry['ok'] else 'FAIL'} {name}: L rms {left['rms_dbfs']:.2f} peak {left['peak_dbfs']:.2f}"
          + (f" (expected rms {expected_rms:.2f} ±{tolerance})" if expected_rms is not None else ''), flush=True)
    return entry


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    assert ROOT in SOCKET.parents and str(ROOT) in str(EXE)
    log = OUT / 'motive-verify.log'
    report = {'ok': False, 'cases': [], 'fixtures': {
        'tone': '440 Hz sine, -24 dBFS peak, stereo, generated in native/audio-mixer.inc',
        'pulse': '1 kHz sine, -12 dBFS peak, 1 s on / 1 s off, generated in native/audio-mixer.inc'},
        'codec': 'AAC 160 kbps inside MKV; peaks carry codec ripple, RMS is the tighter figure',
        'not_exercised': ['monitoring through a device', 'microphone', 'system audio',
                          'noise suppression on voice']}
    process = launch(log)
    report['pid'] = process.pid
    try:
        status = mixer()
        assert status['runtime']['available']
        report['status_contract'] = {key: status[key] for key in
                                     ('meter_point', 'mix_meter_point', 'meter_points', 'signal_path',
                                      'master_limiter', 'tracks', 'monitoring')}
        report['catalogue'] = status['filters']

        # --- protocol refusals: closed catalogue, no plugin names, no raw settings
        clear()
        tone = add('Rechazos', 'tone')
        refusals = []
        for label, command in [
            ('obs plugin id', {'op': 'add_audio_filter', 'input_id': tone, 'filter': {'kind': 'gain_filter', 'db': 10}}),
            ('raw settings', {'op': 'add_audio_filter', 'input_id': tone,
                              'filter': {'kind': 'gain', 'gain_db': 3, 'settings': {'db': 30}}}),
            ('vst', {'op': 'add_audio_filter', 'input_id': tone, 'filter': {'kind': 'vst_filter', 'plugin_path': '/tmp/x.vst'}}),
            ('out of range', {'op': 'add_audio_filter', 'input_id': tone, 'filter': {'kind': 'gain', 'gain_db': 31}}),
            ('self sidechain', {'op': 'add_audio_filter', 'input_id': tone, 'filter': {
                'kind': 'compressor', 'ratio': 4, 'threshold_db': -30, 'attack_ms': 1, 'release_ms': 100,
                'output_gain_db': 0, 'sidechain_input_id': tone}}),
            ('unknown monitoring device', {'op': 'set_audio_monitoring_device', 'device_id': 'no-such-device'}),
            ('track 7', {'op': 'set_audio_tracks', 'input_id': tone, 'tracks': [7]}),
            ('negative sync', {'op': 'set_audio_sync_offset', 'input_id': tone, 'offset_ms': -5}),
        ]:
            reply = subprocess.run([str(EXE), 'ctl', json.dumps(command)], capture_output=True, text=True, timeout=20)
            value = json.loads(reply.stdout)
            refusals.append({'case': label, 'ok': value['ok'], 'code': (value.get('error') or {}).get('code')})
        assert all(not r['ok'] for r in refusals), refusals
        assert mixer()['store']['inputs'][0].get('processing') is None, 'a refused command changed the store'
        report['refusals'] = refusals
        print('PASS refusals:', ', '.join(f"{r['case']}={r['code']}" for r in refusals), flush=True)

        # --- steady levels
        level_case(report, 'reference', [], TONE_RMS, .3)
        level_case(report, 'gain_plus_12', [{'kind': 'gain', 'gain_db': 12}], TONE_RMS + 12, .3)
        level_case(report, 'gain_plus_20_no_limiter', [{'kind': 'gain', 'gain_db': 20}], TONE_RMS + 20, .3)
        limited = level_case(report, 'limiter_ceiling_minus_10',
                             [{'kind': 'gain', 'gain_db': 20}, {'kind': 'limiter', 'threshold_db': -10, 'release_ms': 60}],
                             -10 - 3.01, .3, note='-4 dBFS peak into a -10 dBFS ceiling')
        limited['ok'] = limited['ok'] and limited['measured']['ch1']['peak_dbfs'] <= -10 + .5
        level_case(report, 'limiter_first_then_gain',
                   [{'kind': 'limiter', 'threshold_db': -10, 'release_ms': 60}, {'kind': 'gain', 'gain_db': 20}],
                   TONE_RMS + 20, .3, note='same filters, other order: the chain order is real')

        def bypass(input_id):
            chain = mixer()['store']['inputs'][0]['processing']['filters']
            ctl('set_audio_filter_enabled', input_id=input_id, filter_id=chain[0]['id'], enabled=False)
        level_case(report, 'gain_bypassed', [{'kind': 'gain', 'gain_db': 12}], TONE_RMS, .3, setup=bypass)

        gate = {'kind': 'noise_gate', 'attack_ms': 25, 'hold_ms': 200, 'release_ms': 150}
        level_case(report, 'gate_closed_below_threshold',
                   [{**gate, 'open_threshold_db': -20, 'close_threshold_db': -26}], None, 0,
                   expect_silence=True, note='tone peaks at -24 dBFS, gate opens at -20')
        level_case(report, 'gate_open_above_threshold',
                   [{**gate, 'open_threshold_db': -30, 'close_threshold_db': -36}], TONE_RMS, .3)

        comp = {'kind': 'compressor', 'threshold_db': -30, 'attack_ms': 1, 'release_ms': 1000, 'output_gain_db': 0,
                'sidechain_input_id': None}  # every protocol field is explicit; null means no ducking key
        low = level_case(report, 'compressor_4_to_1_at_minus_24', [{**comp, 'ratio': 4}],
                         TONE_RMS - 4.5, .5, note='6 dB over threshold, 4:1 -> 4.5 dB reduction')
        high = level_case(report, 'compressor_4_to_1_at_minus_12',
                          [{'kind': 'gain', 'gain_db': 12}, {**comp, 'ratio': 4}],
                          TONE_RMS + 12 - 13.5, .5, note='18 dB over threshold, 4:1 -> 13.5 dB reduction')
        two = level_case(report, 'compressor_2_to_1_at_minus_12',
                         [{'kind': 'gain', 'gain_db': 12}, {**comp, 'ratio': 2}],
                         TONE_RMS + 12 - 9, .5, note='18 dB over threshold, 2:1 -> 9 dB reduction')
        slope = (high['measured']['ch1']['rms_dbfs'] - low['measured']['ch1']['rms_dbfs']) / 12
        report['compressor'] = {
            'measured_output_change_db_per_input_db': slope, 'expected': .25,
            'effective_ratio': 1 / slope if slope else None,
            'status_gain_reduction_db': {c['name']: c['probes']['filters'][-1]['gain_reduction_db'] for c in (low, high, two)},
            'ok': close(slope, .25, .03)}
        for case, expected in ((low, 4.5), (high, 13.5), (two, 9.0)):
            case['ok'] = case['ok'] and close(case['probes']['filters'][-1]['gain_reduction_db'], expected, .6)
        print(f"{'PASS' if report['compressor']['ok'] else 'FAIL'} compressor slope {slope:.3f} dB/dB "
              f"(ratio {1 / slope:.2f}:1)", flush=True)

        expander = {'kind': 'expander', 'ratio': 2, 'threshold_db': -20, 'attack_ms': 10, 'release_ms': 50,
                    'output_gain_db': 0, 'detector': 'rms'}
        below = level_case(report, 'expander_below_threshold', [expander], None, 0,
                           note='RMS -27 under a -20 threshold at 2:1: about 7 dB down')
        above = level_case(report, 'expander_above_threshold', [{'kind': 'gain', 'gain_db': 12}, expander], None, 0,
                           note='RMS -15 over the threshold: passes')
        below['ok'] = below['ok'] and close(below['measured']['ch1']['rms_dbfs'], TONE_RMS - 7, 2.0)
        above['ok'] = above['ok'] and close(above['measured']['ch1']['rms_dbfs'], TONE_RMS + 12, 1.0)

        eq_low = level_case(report, 'eq_low_minus_20', [{'kind': 'three_band_eq', 'low_db': -20, 'mid_db': 0, 'high_db': 0}],
                            None, 0, note='440 Hz is close to the 800 Hz crossover of this simple EQ: the level must change, its size is reported, not predicted')
        eq_high = level_case(report, 'eq_high_minus_20', [{'kind': 'three_band_eq', 'low_db': 0, 'mid_db': 0, 'high_db': -20}],
                             None, 0, note='the high band starts at 5 kHz: 440 Hz should be untouched')
        eq_low['ok'] = eq_low['ok'] and abs(eq_low['measured']['ch1']['rms_dbfs'] - TONE_RMS) > .5
        level_case(report, 'eq_all_bands_minus_20',
                   [{'kind': 'three_band_eq', 'low_db': -20, 'mid_db': -20, 'high_db': -20}], TONE_RMS - 20, .3,
                   note='the three bands sum back to the signal, so -20 on each is exactly -20 dB')
        eq_high['ok'] = eq_high['ok'] and close(eq_high['measured']['ch1']['rms_dbfs'], TONE_RMS, .5)

        for method in ('rnnoise', 'speex'):
            level_case(report, f'noise_suppression_{method}_created',
                       [{'kind': 'noise_suppression', 'method': method, 'suppress_level_db': -30}], None, 0,
                       note='only proves the backend loads and runs on a tone; voice is not verified')

        # --- balance and mono
        def balance(value, mono=False):
            def apply(input_id):
                ctl('set_audio_balance', input_id=input_id, balance=value)
                if mono:
                    ctl('set_audio_mono', input_id=input_id, mono=True)
            return apply
        left = level_case(report, 'balance_full_left', [], TONE_RMS, .3, setup=balance(0.0))
        left['ok'] = left['ok'] and left['measured']['ch2']['rms_dbfs'] < SILENCE
        right = level_case(report, 'balance_full_right', [], None, 0, setup=balance(1.0))
        right['ok'] = (right['measured']['ch1']['rms_dbfs'] < SILENCE
                       and close(right['measured']['ch2']['rms_dbfs'], TONE_RMS, .3))
        quarter = level_case(report, 'balance_quarter_left', [], TONE_RMS + 20 * math.log10(math.sin(.75 * math.pi / 2)),
                             .3, setup=balance(0.25), note='sine law: L x sin(67.5 deg), R x sin(22.5 deg)')
        quarter['ok'] = quarter['ok'] and close(quarter['measured']['ch2']['rms_dbfs'],
                                                TONE_RMS + 20 * math.log10(math.sin(.25 * math.pi / 2)), .3)
        mono = level_case(report, 'balance_left_then_mono', [], TONE_RMS - 6.02, .3, setup=balance(0.0, mono=True),
                          note='mono downmix runs after balance: (L + 0) / 2 on both channels')
        mono['ok'] = mono['ok'] and close(mono['measured']['ch2']['rms_dbfs'], TONE_RMS - 6.02, .3)

        # --- tracks: an input routed away from track 1 is absent from the recording
        level_case(report, 'routed_to_track_2_only', [], None, 0, expect_silence=True,
                   setup=lambda input_id: ctl('set_audio_tracks', input_id=input_id, tracks=[2]),
                   note='outputs encode track 1 only')

        # --- polarity: the pulse starts every burst with a positive half cycle
        polarity = {}
        for label, filters in (('normal', []), ('inverted', [{'kind': 'invert_polarity'}])):
            clear()
            pulse = add('Polaridad', 'pulse')
            for spec in filters:
                add_filter(pulse, **spec)
            path, sample, _ = record(6.0)
            samples = decode(path)[0]
            half_cycles = []
            for index in range(4800, len(samples) - 4800):
                quiet = max(abs(x) for x in samples[index - 2400:index:60]) < .01
                if quiet and abs(samples[index]) > .02:
                    half_cycles.append(sum(samples[index:index + 20]))
                    if len(half_cycles) == 2:
                        break
            polarity[label] = {'path': path, 'first_half_cycle_sums': half_cycles,
                               'applied': probe(sample, pulse)['applied']}
        polarity['ok'] = (bool(polarity['normal']['first_half_cycle_sums'])
                          and bool(polarity['inverted']['first_half_cycle_sums'])
                          and all(x > 0 for x in polarity['normal']['first_half_cycle_sums'])
                          and all(x < 0 for x in polarity['inverted']['first_half_cycle_sums']))
        report['polarity'] = polarity
        print(f"{'PASS' if polarity['ok'] else 'FAIL'} invert_polarity: first half cycle "
              f"{polarity['normal']['first_half_cycle_sums']} -> {polarity['inverted']['first_half_cycle_sums']}", flush=True)

        # --- limiter on a transient (honest overshoot figure, no look-ahead in OBS)
        clear()
        pulse = add('Transitorio', 'pulse')
        add_filter(pulse, kind='gain', gain_db=10)
        add_filter(pulse, kind='limiter', threshold_db=-8, release_ms=60)
        path, sample, _ = record(6.0)
        samples = decode(path)[0]
        ceiling = 10 ** (-8 / 20)
        over = [abs(x) for x in samples[48000:] if abs(x) > ceiling * 1.06]
        report['limiter_transient'] = {
            'path': path, 'input_peak_dbfs': PULSE_PEAK + 10, 'ceiling_dbfs': -8,
            'max_peak_dbfs': 20 * math.log10(max(abs(x) for x in samples[48000:])),
            'samples_over_ceiling_plus_half_db': len(over), 'samples': len(samples) - 48000,
            'note': 'burst onsets from silence, where a limiter without look-ahead would overshoot'}
        print('INFO limiter transient:', {k: v for k, v in report['limiter_transient'].items() if k != 'path'}, flush=True)

        # --- sidechain ducking: tone ducked by the pulse, pulse kept off track 1
        clear()
        tone = add('Música', 'tone')
        pulse = add('Voz', 'pulse')
        ctl('set_audio_tracks', input_id=pulse, tracks=[2])
        add_filter(tone, kind='compressor', ratio=4, threshold_db=-30, attack_ms=1, release_ms=50,
                   output_gain_db=0, sidechain_input_id=pulse)
        path, sample, _ = record(8.0)
        polled = []
        for _ in range(16):  # 4 s: two full on/off cycles of the key
            polled.append(probe(mixer()['runtime']['inputs'], tone)['filters'][0]['gain_reduction_db'])
            time.sleep(.25)
        left_samples = decode(path)[0]
        trimmed = left_samples[48000:len(left_samples) - 24000]
        tone_db, pulse_db = tone_levels(trimmed, 440), tone_levels(trimmed, 1000)
        ordered = sorted(tone_db)
        quarter_len = max(len(ordered) // 4, 1)
        loud, ducked = median(ordered[-quarter_len:]), median(ordered[:quarter_len])
        duck = {'path': path, 'tone_440_open_dbfs': loud, 'tone_440_ducked_dbfs': ducked,
                'measured_reduction_db': loud - ducked, 'expected_reduction_db': 13.5,
                'key_1khz_max_dbfs_on_track_1': max(pulse_db),
                'ducked_share_of_windows': sum(1 for x in tone_db if x < (loud + ducked) / 2) / len(tone_db),
                'tone_440_per_100ms_dbfs': [round(x, 2) for x in tone_db],
                'status_gain_reduction_db_polled': polled}
        duck['ok'] = (close(loud, TONE_PEAK, .5) and close(loud - ducked, 13.5, 1.0)
                      and close(max(polled), 13.5, 1.0) and min(polled) < .5
                      and duck['key_1khz_max_dbfs_on_track_1'] < -60
                      and .3 < duck['ducked_share_of_windows'] < .7)
        report['ducking'] = duck
        print(f"{'PASS' if duck['ok'] else 'FAIL'} ducking: open {loud:.2f} ducked {ducked:.2f} "
              f"(-{loud - ducked:.2f} dB, expected 13.5), key on track 1 {max(pulse_db):.1f} dBFS", flush=True)

        # removing the key input releases the ducking instead of leaving a dangling reference
        ctl('remove_audio_input', input_id=pulse)
        after = mixer()['store']['inputs'][0]['processing']['filters'][0]['filter']
        report['ducking']['key_removed_clears_reference'] = after.get('sidechain_input_id') is None
        assert report['ducking']['key_removed_clears_reference'], after

        # --- sync offset: bursts move later by the offset inside one recording
        clear()
        pulse = add('Sincronía', 'pulse')

        def change(begun):
            time.sleep(max(5.0 - (time.monotonic() - begun), 0))
            ctl('set_audio_sync_offset', input_id=pulse, offset_ms=500)
            return time.monotonic() - begun
        path, sample, changed_at = record(12.0, during=change)
        samples = decode(path)[0]
        onsets, index = [], 2400
        while index < len(samples) - 480:
            quiet = max(abs(x) for x in samples[index - 2400:index:60]) < .01
            if quiet and abs(samples[index]) > .02:
                onsets.append(index / 48000)
                index += 48000
            else:
                index += 1
        before = [t % 2 for t in onsets if t < changed_at - .3]
        later = [t % 2 for t in onsets if t > changed_at + 1.5]
        shift = None
        if before and later:
            shift = (median(later) - median(before)) % 2
        sync = {'path': path, 'changed_at_seconds': changed_at, 'onsets_seconds': onsets,
                'native_offset_ns': next(i for i in sample if i['id'] == pulse)['processing'].get('sync_offset_ns'),
                'shift_ms': None if shift is None else shift * 1000, 'expected_ms': 500}
        sync['ok'] = shift is not None and close(shift * 1000, 500, 40)
        report['sync_offset'] = sync
        print(f"{'PASS' if sync['ok'] else 'FAIL'} sync offset: bursts moved {sync['shift_ms']} ms (expected 500)", flush=True)

        # --- persistence through the real application, across a restart
        clear()
        tone = add('Persistente', 'tone', fader_db=-3.0)
        pulse = add('Clave', 'pulse')
        add_filter(tone, kind='gain', gain_db=20)
        add_filter(tone, kind='limiter', threshold_db=-10, release_ms=60)
        add_filter(tone, kind='compressor', ratio=3, threshold_db=-18, attack_ms=6, release_ms=60,
                   output_gain_db=0, sidechain_input_id=pulse)
        ctl('set_audio_sync_offset', input_id=tone, offset_ms=120)
        ctl('set_audio_balance', input_id=tone, balance=.4)
        ctl('set_audio_tracks', input_id=tone, tracks=[1, 3])
        ctl('save_audio_mixer')
        saved_store = mixer()['store']
        on_disk = json.loads((ROOT / 'var/audio-mixer.json').read_text())
        assert as_f32(on_disk) == saved_store and on_disk['version'] == 3, on_disk.get('version')
        stop(process)
        process = launch(log)
        report['restart_pid'] = process.pid
        assert mixer()['store']['inputs'] == []
        ctl('load_audio_mixer')
        time.sleep(1.5)
        loaded = mixer()
        runtime = next(i for i in loaded['runtime']['inputs'] if i['id'] == tone)
        report['persistence'] = {
            'file': str(ROOT / 'var/audio-mixer.json'), 'version': on_disk['version'],
            'store_identical_after_restart': loaded['store'] == saved_store,
            'chain_applied': runtime['processing']['applied'],
            'chain_kinds': [f['kind'] for f in runtime['processing']['filters']],
            'mixers_mask': runtime['processing']['mixers'],
            'native_sync_offset_ns': runtime['processing']['sync_offset_ns'],
            'limited_peak_dbfs': runtime['processing']['filters'][1]['output_peak_dbfs']}
        report['persistence']['ok'] = (report['persistence']['store_identical_after_restart']
                                       and runtime['processing']['applied']
                                       and report['persistence']['chain_kinds'] == ['gain', 'limiter', 'compressor']
                                       and runtime['processing']['mixers'] == 0b101
                                       and runtime['processing']['sync_offset_ns'] == 120_000_000)
        print(f"{'PASS' if report['persistence']['ok'] else 'FAIL'} persistence across restart:",
              {k: v for k, v in report['persistence'].items() if k != 'file'}, flush=True)

        # --- monitoring is described, never switched on here
        devices = ctl('audio_monitoring_devices')['audio_monitoring']
        report['monitoring'] = {'devices_listed': len(devices['devices']), 'selected': devices['selected'],
                                'enabled_inputs_during_run': 0, 'verified_audibly': False}
        clear()
        ctl('save_audio_mixer')  # leave no fixture chain behind in this checkout's store

        failed = [c['name'] for c in report['cases'] if not c['ok']]
        failed += [name for name in ('compressor', 'polarity', 'ducking', 'sync_offset', 'persistence')
                   if not report[name]['ok']]
        report['failed'] = failed
        report['ok'] = not failed
    finally:
        stop(process)
        report['stopped_own_process'] = process.poll() is not None
        (OUT / 'h23-audio-report.json').write_text(json.dumps(report, indent=1, default=str))
    print(json.dumps({'ok': report['ok'], 'failed': report.get('failed'),
                      'report': str(OUT / 'h23-audio-report.json')}, indent=1))
    return 0 if report['ok'] else 1


if __name__ == '__main__':
    os.environ['PATH'] = '/opt/homebrew/bin:' + os.environ.get('PATH', '')
    assert shutil.which('ffmpeg') and shutil.which('ffprobe'), 'FFmpeg is required'
    sys.exit(main())
