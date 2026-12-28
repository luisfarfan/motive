#!/usr/bin/env python3
"""H23: captures of the «Fondo virtual» control in the layer inspector.

Starts one development owner with MOTIVE_UI_VIRTUAL_BACKGROUND (debug builds
open the inspector of the first layer that can have a virtual background),
prepares the layer and each state through the control socket with controlled
content and captures only that owner's window. No input events are
synthesised, so the captures show state, not gestures. Needs an unlocked
screen and the normal screen recording permission of the terminal.
"""
import argparse
import json
import os
import pathlib
import subprocess
import sys
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from verify_h23_video_filters import DATA, ROOT, SOCKET, Owner, import_asset, png  # noqa: E402
from observe_h23_filters_ui import capture, windows  # noqa: E402
from verify_h23_virtual_background import (BEACH, GREEN_SCREEN, SEGMENTATION, person_clip, scene_with,  # noqa: E402
                                           video_layer)

CASES = [
    ('off', None, None),
    ('green-screen-beach', {**GREEN_SCREEN, 'key_color': 0x00ff00}, BEACH),
    ('segmentation-beach', SEGMENTATION, BEACH),
    ('segmentation-blur', SEGMENTATION, {'kind': 'blur', 'radius': 24}),
    ('segmentation-own-image', SEGMENTATION, 'own'),
]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', required=True, type=pathlib.Path)
    args = parser.parse_args()
    out = args.output.absolute()
    out.mkdir(parents=True, exist_ok=False)
    report = {'status': 'FAIL', 'cases': [],
              'commit': subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()}
    inbox = DATA / 'imports'
    inbox.mkdir(parents=True, exist_ok=True)
    os.environ['MOTIVE_UI_VIRTUAL_BACKGROUND'] = '1'
    # One owner for every case: the control is derived from the chain, so it
    # follows each socket command without reopening the inspector.
    owner = Owner(out)
    report['owner_pid'] = owner.pid
    try:
        person_clip(inbox / 'vbui-person.mp4', 1280, 720)
        png(inbox / 'vbui-own.png', 640, 360, lambda x, y: (255, 200, 0) if (x // 80 + y // 80) % 2 else (20, 40, 160))
        assets = {key: import_asset(owner, f'vbui-{key}') for key in ['person.mp4', 'own.png']}
        scene = scene_with(owner, 'Fondo virtual')
        # The floor is the first layer; the inspector must open the clip.
        source, _ = video_layer(owner, scene, 'Cámara de prueba', assets['person.mp4'])
        deadline = time.monotonic() + 120   # a loaded machine shows the window late
        while not any(w['bounds']['Width'] >= 800 for w in windows(owner.pid)) and time.monotonic() < deadline:
            time.sleep(2)
        for name, mode, background in CASES:
            entry = {'name': name}
            report['cases'].append(entry)
            if background == 'own':
                background = {'kind': 'asset', 'asset_id': assets['own.png']['id']}
            if mode:
                owner.call('set_virtual_background', source_id=source, mode=mode, background=background)
                entry['state'] = owner.call('virtual_background', source_id=source)['result']['virtual_background']
            time.sleep(5)
            entry['window'] = capture(owner.pid, out / f'{name}.png')
        report['status'] = 'CAPTURED'
    except Exception as error:   # keep the partial evidence and the reason
        report['error'] = repr(error)
    finally:
        report['owner_exit'] = owner.stop()
        report['socket_removed'] = not SOCKET.exists()
        (out / 'report.json').write_text(json.dumps(report, indent=2) + '\n')
    print(json.dumps({'status': report['status'], 'error': report.get('error'), 'cases': len(report['cases']),
                      'owner_exit': report['owner_exit'], 'output': str(out)}))
    return int(report['status'] != 'CAPTURED')


if __name__ == '__main__':
    raise SystemExit(main())
