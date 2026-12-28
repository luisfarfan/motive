#!/usr/bin/env python3
"""Window captures of "Crear clip vertical" on owned development instances.

Starts this checkout's own target/Motive.app once per case with MOTIVE_UI_CLIP
(debug builds open the library or the clip editor on the first frame), captures
only that process's own window and stops it. One instance per case, because a
locked or occluded screen presents no later frames. No synthetic input events:
the captures show what is drawn, not that a pointer can use it.

Usage: observe_h23_clips_ui.py HORIZONTAL.mkv VERTICAL.mkv [CASE...]
Both are ids of recordings left in var/recordings by verify_h23_clips.py.
"""
import json
import os
import subprocess
import sys
import time

import verify_h23_clips as clips
from observe_h23_filters_ui import windows

OUT = clips.OUT / 'ui'
clips.OUT.mkdir(parents=True, exist_ok=True)


def capture(pid, path):
    end = time.monotonic() + 20
    while not (found := [w for w in windows(pid) if w['bounds']['Width'] >= 800 and w['bounds']['Height'] >= 400]):
        assert time.monotonic() < end, 'No studio window'
        time.sleep(.5)
    # The window exists before its first frame; an empty one is a small file.
    while True:
        subprocess.run(['/usr/sbin/screencapture', '-x', '-o', '-l', str(found[0]['id']), str(path)], check=True, timeout=30)
        if path.stat().st_size > 60_000:
            return
        assert time.monotonic() < end, 'The window stayed empty'
        time.sleep(.5)


def main(horizontal, vertical, *only):
    OUT.mkdir(exist_ok=True)
    layer = None
    cases = {'center': (horizontal, 'center_crop'), 'follow': (horizontal, 'follow_layer'),
             'stacked': (horizontal, 'stacked'), 'vertical': (vertical, 'center_crop'),
             'compact': (horizontal, 'stacked'), 'library': ('library', None), 'running': ('library', 'center_crop')}
    for name, (target, preset) in cases.items():
        if only and name not in only:
            continue
        os.environ.pop('MOTIVE_UI_CLIP', None)
        os.environ.pop('MOTIVE_UI_SIZE', None)
        # The framing is a saved setting: the first instance prepares it.
        app = clips.Studio()
        try:
            if layer is None:
                # Only the built-in project exists again after a restart.
                graph = app.state()['project']['graph']
                scene = next(s for s in graph['scenes'] if s['id'] == graph['active_scene'])
                layer = scene['layers'][-1]['id']
            framing = {'center_crop': {'preset': 'center_crop'}, 'follow_layer': {'preset': 'follow_layer', 'layer_id': layer},
                       'stacked': {'preset': 'stacked', 'top': {'area': 'layer', 'layer_id': layer}, 'bottom': {'area': 'center'}}}
            if preset:
                app.call('set_clip_framing', framing=framing[preset])
            app.quit()
        except BaseException:
            app.kill()
            raise
        app.forget()
        os.environ['MOTIVE_UI_CLIP'] = target
        if name == 'compact':
            os.environ['MOTIVE_UI_SIZE'] = '1024x780'
        app = clips.Studio()
        try:
            if name == 'running':
                app.call('create_clip', recording_id=horizontal, framing=framing['stacked'])
            time.sleep(1.5)
            capture(app.process.pid, OUT / f'{name}.png')
            job = app.clips()['job']
            print(json.dumps({name: job and [job['phase'], job.get('error')]}))
            app.quit()
        except BaseException:
            app.kill()
            raise
        app.forget()


if __name__ == '__main__':
    main(*sys.argv[1:])
