#!/usr/bin/env python3
"""Window captures of the "Filtros" inspector on owned development instances.

For each case starts target/debug/motive from this checkout with
MOTIVE_UI_FILTERS (debug builds add the listed filters to the first layer's
source, open its inspector and expand the last filter on the first frame),
captures only that process's own window and stops it. One instance per case,
because a locked or occluded screen presents no later frames. No synthetic
input events and no other window. The captures show what the section renders;
pointer gestures on its controls are not exercised here.
"""
import argparse
import json
import os
import pathlib
import subprocess
import time

from verify_h23_video_filters import DATA, OBS, ROOT, SOCKET, Owner, import_asset, png

WINDOWS = '''
ObjC.import('CoreGraphics');
const all = ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo($.kCGWindowListOptionAll, 0)));
JSON.stringify(all.filter(w => w.kCGWindowOwnerPID == __OWNER__ && w.kCGWindowLayer == 0)
    .map(w => ({id: w.kCGWindowNumber, bounds: w.kCGWindowBounds, onscreen: !!w.kCGWindowIsOnscreen})));
'''

# One capture per case: the last filter of the list is the expanded one.
CASES = [
    ('empty-chain', 1),
    ('chroma_key', [{'kind': 'chroma_key', 'key': 'custom', 'key_color': 0x20c040, 'similarity': 420, 'smoothness': 90,
                     'spill': 120, 'opacity': 1.0, 'contrast': 0.0, 'brightness': 0.0, 'gamma': 0.0}]),
    ('color_key', ['color_key']),
    ('luma_key', ['luma_key']),
    ('crop', ['crop']),
    ('crop_absolute', [{'kind': 'crop', 'relative': False, 'left': 40, 'top': 30, 'right': 0, 'bottom': 0,
                        'width': 640, 'height': 360}]),
    ('color_correction', ['color_correction']),
    ('lut', ['lut']),
    ('image_mask', ['image_mask']),
    ('sharpen', ['sharpen']),
    ('scroll', [{'kind': 'scroll', 'speed_x': 80.0, 'speed_y': 0.0, 'limit_width': 640, 'limit_height': 360,
                 'looping': True}]),
    ('scale', [{'kind': 'scale', 'target': {'mode': 'size', 'width': 1280, 'height': 720}, 'sampling': 'lanczos',
                'undistort': False}]),
    ('render_delay', ['render_delay']),
    ('blur', ['blur']),
    ('chain-of-three', ['crop', 'color_correction', 'blur']),
]


def windows(pid):
    listed = subprocess.run(['/usr/bin/osascript', '-l', 'JavaScript', '-e', WINDOWS.replace('__OWNER__', str(pid))],
                            capture_output=True, text=True, timeout=30, check=True)
    return json.loads(listed.stdout)


def capture(pid, path):
    deadline = time.monotonic() + 20
    while True:   # a loaded machine may list the window a few seconds late
        candidates = [w for w in windows(pid) if w['bounds']['Width'] >= 800 and w['bounds']['Height'] >= 400]
        if candidates or time.monotonic() > deadline:
            break
        time.sleep(1)
    assert len(candidates) == 1, f'Expected one studio window of the owner: {candidates}'
    time.sleep(1)
    subprocess.run(['/usr/sbin/screencapture', '-x', '-o', '-l', str(candidates[0]['id']), str(path)],
                   check=True, timeout=30)
    assert path.stat().st_size > 10_000, 'Empty capture'
    return candidates[0]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', required=True, type=pathlib.Path)
    parser.add_argument('--only', nargs='*', help='case names; default all')
    args = parser.parse_args()
    out = args.output.absolute()
    out.mkdir(parents=True, exist_ok=False)
    report = {'status': 'FAIL', 'cases': [],
              'commit': subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()}
    # Assets for the LUT and mask pickers, through the usual private inbox.
    inbox = DATA / 'imports'
    inbox.mkdir(parents=True, exist_ok=True)
    png(inbox / 'h23-ui-mask.png', 320, 180, lambda x, y: (255, 255, 255) if x < 160 else (0, 0, 0))
    (inbox / 'h23-ui-lut.png').write_bytes(
        (OBS / 'PlugIns/obs-filters.plugin/Contents/Resources/LUTs/invert.png').read_bytes())
    pending = ['h23-ui-mask.png', 'h23-ui-lut.png']
    try:
        for name, wanted in CASES:
            if args.only and name not in args.only:
                continue
            case = out / name
            case.mkdir()
            os.environ['MOTIVE_UI_FILTERS'] = json.dumps(wanted)
            owner = Owner(case)
            entry = {'name': name, 'owner_pid': owner.pid}
            report['cases'].append(entry)
            try:
                while pending:
                    import_asset(owner, pending.pop())
                state = owner.call('status', record=False)['state']
                graph = state['project']['graph']
                scene = next(s for s in graph['scenes'] if s['id'] == graph['active_scene'])
                source = scene['layers'][0]['source_id']
                chain = owner.call('video_filters', source_id=source)['result']['filters']
                entry['chain'] = [f['settings']['kind'] for f in chain]
                assert len(chain) == (len(wanted) if isinstance(wanted, list) else 0), 'Chain was not prepared'
                time.sleep(2)
                entry['window'] = capture(owner.pid, out / f'{name}.png')
            finally:
                entry['owner_exit'] = owner.stop()
                entry['socket_removed'] = not SOCKET.exists()
        report['status'] = 'CAPTURED'
    except Exception as error:   # keep the partial evidence and the reason
        report['error'] = repr(error)
    finally:
        (out / 'report.json').write_text(json.dumps(report, indent=2) + '\n')
    print(json.dumps({'status': report['status'], 'error': report.get('error'), 'cases': len(report['cases']),
                      'exits': sorted({c.get('owner_exit') for c in report['cases']}, key=str), 'output': str(out)}))
    return int(report['status'] != 'CAPTURED')


if __name__ == '__main__':
    raise SystemExit(main())
