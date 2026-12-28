#!/usr/bin/env python3
"""H23 live captions: real on-device recognition over synthesised speech.

`say` writes phrases separated by silence to a file; this checkout's debug build
plays it through the mixer's `pulse` fixture (MOTIVE_TEST_SPEECH_FILE), so no
microphone, speaker or person's voice is involved. It records with captions on
and compares the .srt with the speech heard in the recording itself. Starts and
stops only its own process. About a minute and a half per language.

    python3 scripts/verify_h23_captions.py --language es-MX
    python3 scripts/verify_h23_captions.py --language en-US
"""
import argparse, array, difflib, json, os, pathlib, re, shutil, subprocess, time, unicodedata

ROOT = pathlib.Path(__file__).resolve().parents[1]
DATA = ROOT / 'var'
SOCKET = DATA / 'run/motive.sock'
CONTENTS = ROOT / 'target/h23/Contents'   # Same layout as scripts/bundle.py.
EXE = CONTENTS / 'MacOS/motive'
SPEECH = {
    'es-MX': ('Paulina', ['Hola, bienvenidos al directo de hoy.', 'Vamos a construir un estudio desde cero.',
                          'Primero revisamos el sonido y después la cámara.', 'Si tienes una pregunta, escríbela en el chat.']),
    'en-US': ('Samantha', ['Hello and welcome to the show.', 'Today we are building a studio from scratch.',
                           'First we check the sound and then the camera.', 'If you have a question, write it in the chat.']),
}
GAP = 1.6   # Seconds of silence after each phrase.

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--language', choices=SPEECH, default='es-MX')
parser.add_argument('--cpu', action='store_true', help='only compare CPU with captions off and on')
args = parser.parse_args()
voice, phrases = SPEECH[args.language]
OUT = DATA / f'evidence/h23-captions-{args.language}-{time.time_ns()}'
report = {'ok': False, 'language': args.language, 'voice': voice}
app = None


def run(*command):
    done = subprocess.run([str(x) for x in command], capture_output=True)
    assert done.returncode == 0, (command, done.stderr[-2000:])
    return done.stdout


def ctl(op, expect=True, **fields):
    done = subprocess.run([str(EXE), 'ctl', json.dumps({'op': op, **fields})], capture_output=True, text=True, timeout=30)
    value = json.loads(done.stdout)
    assert value['ok'] == expect, value
    seen.append(done.stdout)
    return value


seen = []          # Every reply, to prove that none carries what was said.


def wait(what, read, test, timeout=20):
    end = time.monotonic() + timeout
    while not test(value := read()):
        assert time.monotonic() < end, (what, value)
        time.sleep(.1)
    return value


def captions():
    return ctl('captions')['captions']


def samples(path, rate=16000):
    return array.array('f', run('ffmpeg', '-nostdin', '-v', 'error', '-i', path, '-vn', '-ac', '1', '-ar', rate, '-f', 'f32le', '-'))


def phrases_heard(path, rate=16000, frame=160):
    """Start and end, in seconds, of each stretch of speech in the file."""
    data, spans, quiet, start = samples(path), [], 0, None
    for i in range(0, len(data) - frame, frame):
        loud = max(abs(v) for v in data[i:i + frame]) > .02
        at = i / rate
        if loud:
            start = at if start is None else start
            quiet = 0
        elif start is not None:
            quiet += frame / rate
            if quiet > .9:
                spans.append((start, at - quiet))
                start = None
    if start is not None:
        spans.append((start, len(data) / rate))
    return spans


def seconds(text):
    h, m, s = text.replace(',', '.').split(':')
    return int(h) * 3600 + int(m) * 60 + float(s)


def plain(text):
    text = ''.join(c for c in unicodedata.normalize('NFD', text.lower()) if not unicodedata.combining(c))
    return re.findall(r'\w+', text)


def read_srt(path):
    cues = []
    for block in path.read_text().strip().split('\n\n'):
        number, times, *lines = block.split('\n')
        start, end = map(seconds, times.split(' --> '))
        assert int(number) == len(cues) + 1 and end > start and 1 <= len(lines) <= 2 and all(len(x) <= 42 for x in lines), block
        assert not cues or start >= cues[-1]['end'] - .001, ('overlap', block)
        cues.append({'start': start, 'end': end, 'text': ' '.join(lines)})
    return cues


def appearance(path, heard, box, fps=30):
    """Seconds from each phrase's first sound to its first change on screen."""
    size = 160 * 40
    raw = run('ffmpeg', '-nostdin', '-v', 'error', '-i', path, '-vf', f'fps={fps},crop={box},scale=160:40,format=gray', '-f', 'rawvideo', '-')
    frames = [raw[i:i + size] for i in range(0, len(raw) - size + 1, size)]
    changed = [False] + [sum(abs(x - y) for x, y in zip(a, b)) / size > .15 for a, b in zip(frames, frames[1:])]
    found = []
    for start, _ in heard:
        first = next((i for i in range(int(start * fps) + 3, len(changed)) if changed[i]), None)
        if start > .1 and first and first / fps - start < 3:
            found.append(round(first / fps - start, 2))
    return found


def record(name, action):
    started = ctl('start_recording')['state']
    wait('recording', lambda: ctl('status')['state']['output'], lambda o: o == 'recording')
    assert wait('captioned', captions, lambda c: c['recording']['captioned'])
    began = time.monotonic()
    action()
    ctl('stop_output')
    last = wait('sidecar', lambda: captions()['recording'], lambda r: r['last'] and r['last']['recording'] in started['output_path'] and not r['finishing'])['last']
    path = ROOT / started['output_path']
    assert last['state'] == 'written' and not last['incomplete'], last
    cues, heard = read_srt(path.with_suffix('.srt')), phrases_heard(path)
    vtt = path.with_suffix('.vtt').read_text()
    assert vtt.startswith('WEBVTT\n') and vtt.count(' --> ') == len(cues)
    rows = []
    for start, end in heard:
        # Phrases cut by a pause or by either end of the file have no clean edge.
        if end - start < 1:
            continue
        mine = [c for c in cues if c['start'] < end + .3 and c['end'] > start - .3]
        assert mine, ('speech without captions', start, end, cues)
        text = ' '.join(c['text'] for c in mine)
        score, phrase = max((difflib.SequenceMatcher(None, plain(text), plain(p)).ratio(), p) for p in phrases)
        rows.append({'speech': [round(start, 2), round(end, 2)], 'cues': [mine[0]['start'], mine[-1]['end']],
                     'start_error': round(mine[0]['start'] - start, 3), 'end_error': round(mine[-1]['end'] - end, 3),
                     'text': text, 'phrase': phrase, 'match': round(score, 2)})
    box = 'iw*.59:ih*.22:iw*.2:ih*.72' if name == 'wide' else 'iw*.9:ih*.11:iw*.05:ih*.62'
    result = {'first_text_after_s': appearance(path, heard, box), 'file': str(path), 'seconds': round(time.monotonic() - began, 1), 'cues': len(cues), 'phrases': rows}
    report[name] = result
    for suffix in ('.srt', '.vtt'):
        shutil.copy2(path.with_suffix(suffix), OUT / f'{name}{suffix}')
    folder = OUT / name
    folder.mkdir()
    run('ffmpeg', '-nostdin', '-v', 'error', '-i', path, '-vf', 'fps=5,scale=960:-2' if name == 'wide' else 'fps=5,scale=540:-2', folder / '%03d.png')
    run('ffmpeg', '-nostdin', '-v', 'error', '-i', path, '-vf', 'fps=1,scale=480:-2,tile=5x5', '-frames:v', '1', OUT / f'{name}-sheet.png')
    print(name, 'first text after', result['first_text_after_s'], json.dumps(rows, ensure_ascii=False, indent=1), flush=True)
    worst = max(abs(r['start_error']) for r in rows)
    result['worst_start_error'] = worst
    return result


def cpu(pids):
    total = 0
    for line in run('ps', '-o', 'time=', '-p', ','.join(map(str, pids))).decode().split():
        minutes, rest = line.rsplit(':', 1)
        total += sum(int(x) * 60 ** (i + 1) for i, x in enumerate(reversed(minutes.split(':')))) + float(rest)
    return total


def everyone():
    table = {}
    for line in run('ps', '-Ao', 'pid=,time=,comm=').decode(errors='replace').splitlines():
        pid, spent, name = line.split(None, 2)
        minutes, rest = spent.rsplit(':', 1)
        value = sum(int(x) * 60 ** (i + 1) for i, x in enumerate(reversed(minutes.split(':')))) + float(rest)
        table[int(pid)] = (name.rsplit('/', 1)[-1], value)
    return table


def measure(span=8):
    before, at = everyone(), time.monotonic()
    time.sleep(span)
    after, span = everyone(), time.monotonic() - at
    spent = {pid: (name, (value - before.get(pid, (0, 0))[1]) / span * 100) for pid, (name, value) in after.items()}
    # Recognition may also run in Apple's own services; Siri's daemons are not part of it.
    services = {}
    for name, value in spent.values():
        if re.search('speech|asr|dictation|aned|modelmanager|corespeech', name, re.I):
            services[name] = round(services.get(name, 0) + value, 2)
    return {'motive_percent': round(spent[app.pid][1], 1), 'speech_services_percent': services}


try:
    assert not SOCKET.exists(), f'Another instance or a stale socket owns {SOCKET}'
    OUT.mkdir(parents=True)
    parts = []
    for index, phrase in enumerate(phrases):
        part = OUT / f'p{index}.wav'
        run('say', '-v', voice, '-o', part, '--data-format=LEF32@48000', phrase)
        parts.append(part)
    inputs = [x for part in parts for x in ('-i', part)]
    chain = ''.join(f'[{i}]apad=pad_dur={GAP}[a{i}];' for i in range(len(parts))) + ''.join(f'[a{i}]' for i in range(len(parts)))
    run('ffmpeg', '-nostdin', '-v', 'error', *inputs, '-filter_complex', f'{chain}concat=n={len(parts)}:v=0:a=1', '-c:a', 'pcm_f32le', '-ar', '48000', OUT / 'speech.wav')
    EXE.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(ROOT / 'target/debug/motive', EXE)
    shutil.copy2(ROOT / '.deps/OBS.app/Contents/MacOS/obs-ffmpeg-mux', EXE.parent / 'obs-ffmpeg-mux')
    if not (CONTENTS / 'Frameworks').exists():
        (CONTENTS / 'Frameworks').symlink_to(ROOT / '.deps/OBS.app/Contents/Frameworks')
    with (OUT / 'app.log').open('w') as log:
        app = subprocess.Popen([str(EXE)], cwd=ROOT, env={**os.environ, 'MOTIVE_TEST_SPEECH_FILE': str(OUT / 'speech.wav')}, stdout=log, stderr=log)
    wait('app', lambda: subprocess.run([str(EXE), 'ctl', '{"op":"status"}'], capture_output=True).returncode, lambda c: c == 0, 30)

    # Off by default, and it says what is missing instead of listening.
    state = captions()
    assert state['phase'] == 'off' and not state['enabled'] and state['on_device'], state
    ctl('configure_captions', input_id=None, language=args.language)
    assert ctl('set_captions', expect=False, enabled=True)['error']['code'] == 'CAPTIONS_INPUT_REQUIRED'
    models = {l['id']: l['model'] for l in wait('languages', captions, lambda c: all(l['model'] not in ('checking', 'not_checked') for l in c['languages']))['languages']}
    report['models'] = models
    ctl('add_audio_input', name='Voz de prueba', source={'kind': 'pulse'})
    voice_id = ctl('audio_mixer')['audio_mixer']['store']['inputs'][0]['id']
    missing = next((l for l, m in models.items() if m == 'not_installed'), None)
    if missing:                    # No model: it stays off and never asks a server.
        ctl('configure_captions', input_id=voice_id, language=missing)
        ctl('set_captions', enabled=True)
        off = wait('refused', captions, lambda c: c['phase'] == 'error')
        assert off['code'] == 'CAPTIONS_MODEL_MISSING' and not off['enabled'], off
        report['without_model'] = {'language': missing, 'code': off['code'], 'enabled': off['enabled']}
    ctl('configure_captions', input_id=voice_id, language=args.language)

    scene = ctl('status')['state']['project']['graph']['active_scene']
    # A light picture behind the text: the hardest case for white letters.
    ctl('create_overlay', scene_id=scene, name='Fondo claro', definition={'kind': 'shape', 'shape': 'rectangle', 'width': 1920,
                'height': 1080, 'color': 0xf2ead8, 'opacity': 1.0, 'border_color': None, 'border_width': 0})
    graph = ctl('status')['state']['project']['graph']
    layer = next(l for s in graph['scenes'] for l in s['layers'] if l['source_id'] not in ('main', 'overlay'))
    for variant, box in (('horizontal', (0, 0, 960, 540)), ('vertical', (0, 0, 540, 960))):
        wanted = dict(layer['layouts'][variant], **dict(zip(('x', 'y', 'width', 'height'), map(float, box))))
        ctl('set_transform', scene_id=scene, layer_id=layer['id'], variant=variant, transform=wanted)
    source = ctl('add_caption_overlay', scene_id=scene, style='box')['result']['source_id']
    if args.cpu:                   # Same recording, first without captions and then with them.
        ctl('start_recording')
        wait('recording', lambda: ctl('status')['state']['output'], lambda o: o == 'recording')
        time.sleep(3)
        report['cpu_off'] = [measure(), measure()]
        ctl('set_captions', enabled=True)
        wait('on screen', captions, lambda c: c['sources'][0]['on_screen'], 15)
        report['cpu_on'] = [measure(), measure()]
        report['delay_ms'] = captions()['delay_ms']
        ctl('stop_output')
        last = wait('sidecar', lambda: captions()['recording'], lambda r: r['last'] and not r['finishing'])['last']
        assert last['state'] == 'written', last
        report['ok'] = True
        raise SystemExit
    ctl('set_captions', enabled=True)
    ready = wait('listening', captions, lambda c: c['phase'] == 'listening')
    report['engine'] = ready['engine']
    wait('on screen', captions, lambda c: c['sources'][0]['on_screen'], 15)

    def wide():
        time.sleep(13)
        ctl('pause_output_target', target='recording')
        time.sleep(3.3)
        ctl('resume_output_target', target='recording')
        time.sleep(9)
    record('wide', wide)
    ctl('set_variant', variant='vertical')
    ctl('set_caption_style', source_id=source, style='outline')

    def tall():
        time.sleep(7)
        ctl('set_caption_style', source_id=source, style='band')
        time.sleep(6)
    record('tall', tall)
    status = captions()
    report['delay_ms'], report['dropped_blocks'] = status['delay_ms'], status['dropped_blocks']
    assert status['dropped_blocks'] == 0

    # A muted input is silence: nothing new appears and the last phrase leaves.
    ctl('set_audio_mute', input_id=voice_id, muted=True)
    time.sleep(8)
    for _ in range(5):
        assert not captions()['sources'][0]['on_screen']
        time.sleep(.5)
    ctl('set_captions', enabled=False)
    wait('off', captions, lambda c: c['phase'] == 'off')

    listed = wait('library', lambda: ctl('recordings')['recordings']['items'],
                  lambda items: sum(i['captions'] == ['srt', 'vtt'] for i in items) >= 2)
    report['listed'] = [i['id'] for i in listed if i['captions']]
    ctl('request_shutdown')
    app.wait(timeout=20)

    # What was said is nowhere but on screen and in the files.
    everything = ' '.join(plain(' '.join(seen) + (OUT / 'app.log').read_text()))
    for phrase in phrases:
        words = plain(phrase)
        for i in range(len(words) - 2):
            assert ' '.join(words[i:i + 3]) not in everything, ('spoken text exposed', words[i:i + 3])
    for name in ('wide', 'tall'):
        assert report[name]['worst_start_error'] <= .5, report[name]
        # The file's first moment and the pause cut a phrase; the rest must match.
        whole = sorted(r['match'] for r in report[name]['phrases'] if r['speech'][0] > .1)
        assert min(whole[name == 'wide':]) >= .85, report[name]
    report['ok'] = True
finally:
    if app and app.poll() is None:        # Only the process started above.
        subprocess.run([str(EXE), 'ctl', '{"op":"request_shutdown"}'], capture_output=True, timeout=30)
        try:
            app.wait(timeout=20)
        except subprocess.TimeoutExpired:
            app.terminate()
    if OUT.exists():
        (OUT / 'report.json').write_text(json.dumps(report, ensure_ascii=False, indent=2) + '\n')
    print(json.dumps({k: v for k, v in report.items() if k not in ('wide', 'tall')}, ensure_ascii=False), OUT)
