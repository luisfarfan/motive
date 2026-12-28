#!/usr/bin/env python3
"""Window captures of «Subtítulos» on owned development instances.

MOTIVE_UI_CAPTIONS (debug builds only) opens the panel on the first frame. One
instance per case, because a locked or occluded screen presents no later frames.
Only that process's own window is captured and no input is sent, so gestures on
the controls are not exercised here.
"""
import argparse, json, os, pathlib, subprocess, time

from observe_h23_filters_ui import windows
from verify_h23_video_filters import DATA, SOCKET, Owner


def capture(pid, path):
    """The process's only window, whatever its size: Stage Manager shrinks it."""
    deadline = time.monotonic() + 20
    while not (found := windows(pid)) and time.monotonic() < deadline:
        time.sleep(1)
    assert len(found) == 1, f'Expected one window of the owner: {found}'
    subprocess.run(['/usr/sbin/screencapture', '-x', '-o', '-l', str(found[0]['id']), str(path)], check=True, timeout=30)
    assert path.stat().st_size > 10_000, 'Empty capture'
    return found[0]


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--output', required=True, type=pathlib.Path)
parser.add_argument('--speech', type=pathlib.Path, help='48 kHz file for the listening case')
parser.add_argument('--case', action='append', help='Only this case; may be repeated')
args = parser.parse_args()
out = args.output.absolute()
out.mkdir(parents=True)
if args.speech:
    os.environ['MOTIVE_TEST_SPEECH_FILE'] = str(args.speech.absolute())
settings = DATA / 'captions.json'
for name, language, view in (('model-missing', 'es-ES', 'language'), ('add', 'es-MX', 'screen'), ('styles', 'es-MX', 'screen'),
                             ('off', 'es-MX', '1'), ('listening', 'es-MX', '1')):
    if args.case and name not in args.case:
        continue
    os.environ['MOTIVE_UI_CAPTIONS'] = view
    settings.write_text(json.dumps({'version': 1, 'input_id': None, 'language': language}))
    (out / name).mkdir()
    owner = Owner(out / name)
    try:
        if name in ('listening', 'styles'):
            owner.call('add_audio_input', name='Voz de prueba', source={'kind': 'pulse'})
            voice = owner.call('audio_mixer')['audio_mixer']['store']['inputs'][0]['id']
            owner.call('configure_captions', input_id=voice, language=language)
            scene = owner.call('scenes')['current_scene']
            owner.call('add_caption_overlay', scene_id=scene, style='box')
            owner.call('set_captions', enabled=True)
        time.sleep(5)
        print(name, owner.call('captions')['captions']['phase'], capture(owner.pid, out / f'{name}.png')['bounds'])
    finally:
        print(name, 'exit', owner.stop(), 'socket removed', not SOCKET.exists())
