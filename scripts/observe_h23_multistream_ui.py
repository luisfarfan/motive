#!/usr/bin/env python3
"""Window captures of the simultaneous destinations on owned instances.

Each case starts target/debug/motive from this checkout with
MOTIVE_UI_MULTISTREAM (debug builds select those destinations and open the
outputs panel, or the confirmation sheet), captures only that process's own
window and stops it. Receivers are local and started here. No synthetic input:
clicks on the controls are not exercised by this script.
"""
import argparse
import json
import os
import pathlib
import time

from observe_h23_filters_ui import capture
from verify_h23_multistream import Run, key, receiver


def selection(receivers):
    return [{'destination': {'kind': 'local', 'transport': r.transport, 'port': r.port}, 'profile_id': None} for r in receivers]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', required=True, type=pathlib.Path)
    out = parser.parse_args().output.absolute()
    out.mkdir(parents=True, exist_ok=False)
    report = {}
    for name in ('panel', 'sheet', 'live'):
        case = out / name
        case.mkdir()
        receivers = [receiver(kind, case / kind) for kind in ('rtmp', 'srt')]
        if name == 'live':
            receivers[0].kill()   # one row fails, the other goes live
        prefix = '' if name == 'panel' else name + ':'
        os.environ['MOTIVE_UI_MULTISTREAM'] = prefix + json.dumps(selection(receivers))
        run = None
        try:
            run = Run(case, tone=name != 'live')
            assert {d['key'] for d in run.multi()['destinations']} == {key(r) for r in receivers}, 'Selection was not prepared'
            if name == 'live':
                assert sorted(d['phase'] for d in run.multi()['destinations']) == ['active', 'error']
            time.sleep(2)
            report[name] = {'window': capture(run.owner.pid, out / f'{name}.png'),
                            'phases': [d['phase'] for d in run.multi()['destinations']]}
            if name == 'live':
                run.call('stop_multistream')
                run.idle()
        finally:
            if run:
                report.setdefault(name, {})['owner_exit'] = run.owner.stop()
            for r in receivers:
                if r.transport == 'rtmp':
                    r.kill()
                else:
                    r.lib.srt_close(r.listener)
    (out / 'report.json').write_text(json.dumps(report, indent=2))
    print(json.dumps(report))


if __name__ == '__main__':
    main()
