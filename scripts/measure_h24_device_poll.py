#!/usr/bin/env python3
"""H24: control round trips of an owned instance while the machine is loaded.

Starts one development owner from this checkout (data and socket under ./var),
adds CPU load with processes started here and sends `status` over the control
socket at a steady rhythm. A reply that is late is sampled while it is still
pending, so the report keeps what the owner thread was doing at that moment.

A debug build started with MOTIVE_DEVICE_POLL_TRACE reports every device poll
its owner receives. The controlled test window is opened and closed during the
run to see the polled list follow it.

macOS lowers the app to the throttled band when the screen locks: every
thread drops to priority 4 and so do the requests it sends to system services.
The run records the owner's thread priorities so that shows.
Two switches control it for the process started here and nothing else:
--app-nap off passes `-NSAppSleepDisabled YES` on its command line (the Cocoa
argument domain; no preference is written), and --background puts it in that
band from the start with taskpolicy(8) instead of waiting for macOS to do it.
--burner-band background starts the load in the same band.

No capture, device, network or other Motive instance is used, and only the
processes started here are stopped, by pid. Results stay in the ignored ./var
directory.
"""
import argparse
import hashlib
import json
import os
import pathlib
import re
import socket
import subprocess
import sys
import threading
import time

ROOT = pathlib.Path(__file__).resolve().parents[1]
DATA = ROOT / 'var'
SOCKET = DATA / 'run/motive.sock'
TRACE = 'MOTIVE_DEVICE_POLL '
NO_REPLY = 30   # seconds a client waits; the control thread answers TIMEOUT after 5
# Frames worth counting in a sample of the owner taken during a late reply.
FRAMES = ['motive_devices', 'window_inventory', 'capture_applications', 'camera_devices', 'audio_inventory',
          'capture_displays', 'authorizationStatusForMediaType', 'TCCAccessPreflight',
          'CGPreflightScreenCaptureAccess', 'CGWindowListCopyWindowInfo', '_LSCopyApplicationInformation',
          'AVCaptureDeviceDiscoverySession', 'obs_get_source_properties',
          'xpc_connection_send_message_with_reply_sync', 'mach_msg2_trap', '__CFRunLoopServiceMachPort']


class Owner:
    def __init__(self, binary, out, awake):
        assert binary.is_file(), f'Build first: {binary} is missing'
        assert not SOCKET.exists(), f'{SOCKET} exists: another owner uses this checkout'
        env = {k: v for k, v in os.environ.items() if not k.startswith('DYLD_')}
        env['MOTIVE_DEVICE_POLL_TRACE'] = '1'
        self.out, self.log_path = out, out / 'owner.log'
        self.log = self.log_path.open('x')
        arguments = ['-NSAppSleepDisabled', 'YES'] if awake else []
        self.process = subprocess.Popen([str(binary)] + arguments, cwd=ROOT, env=env, stdout=self.log, stderr=self.log)
        self.pid, self.started, self.started_unix = self.process.pid, time.monotonic(), time.time()
        self.pending_since, self.samples, self.sample_limit = None, [], 0
        try:
            deadline = time.monotonic() + 180
            while True:   # the socket exists before the core answers its first command
                assert self.process.poll() is None, 'Owner exited at startup; see owner.log'
                assert time.monotonic() < deadline, 'Owner startup timeout'
                if SOCKET.exists():
                    try:
                        reply, _ = self.once({'op': 'status'})
                        if reply.get('ok') is True:
                            break
                    except (OSError, ValueError):
                        pass
                time.sleep(.25)
            assert reply['state']['pid'] == self.pid, 'Control socket belongs to another process'
            self.ready_s = round(time.monotonic() - self.started, 2)
        except BaseException:
            self.stop()
            raise

    def once(self, command):
        started = time.monotonic()
        self.pending_since = started
        try:
            with socket.socket(socket.AF_UNIX) as channel:
                channel.settimeout(NO_REPLY)
                channel.connect(str(SOCKET))
                assert channel.getsockopt(0, 2) == self.pid, 'Connected peer is not the owner started here'
                channel.sendall((json.dumps({'command': command, 'origin': 'cli'}) + '\n').encode())
                with channel.makefile('rb') as response:
                    value = json.loads(response.readline(8 * 1024 * 1024))
        except TimeoutError:
            # Not even the control thread's own TIMEOUT arrived: the process is not running.
            value = {'ok': False, 'error': {'code': 'NO_REPLY'}}
        finally:
            self.pending_since = None
        return value, time.monotonic() - started

    def watch(self, late, limit, stop):
        """Sample the owner while one reply has been pending for `late` seconds."""
        self.sample_limit, sampled = limit, None
        while not stop.wait(.05):
            since = self.pending_since
            if since is None or since == sampled or time.monotonic() - since < late or len(self.samples) >= limit:
                continue
            sampled = since
            path = self.out / f'late-{len(self.samples) + 1}.sample.txt'
            self.samples.append({'at_s': round(since - self.started, 2), 'file': path.name})
            subprocess.run(['/usr/bin/sample', str(self.pid), '1', '-file', str(path)], capture_output=True, timeout=60)

    def stop(self):
        if self.process.poll() is None:
            try:
                self.once({'op': 'shutdown'})
                self.process.wait(30)
            except Exception:
                pass
        if self.process.poll() is None:
            self.process.terminate()   # only the pid started above
            try:
                self.process.wait(10)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait(10)
            # An owner that did not shut down leaves the socket it bound. It
            # is gone now, so this is the explicit cleanup the next run needs.
            SOCKET.unlink(missing_ok=True)
        self.log.close()
        return self.process.returncode


def priorities(pid):
    """Scheduler priority of each thread, main thread first (ps -M)."""
    listed = subprocess.run(['/bin/ps', '-M', '-p', str(pid), '-o', 'pri'], capture_output=True, text=True).stdout.split('\n')[1:]
    values = [int(found.group(1)) for found in (re.search(r'(\d+)[A-Z]?\s*$', line) for line in listed) if found]
    return {'main': values[0], 'highest': max(values), 'lowest': min(values), 'threads': len(values)} if values else None


def neighbours(own):
    """Other Motive processes on this machine: their windows and load are not controlled here."""
    listed = subprocess.run(['/usr/bin/pgrep', '-fl', r'(/target/debug/motive|Motive\.app/Contents/MacOS/)'],
                            capture_output=True, text=True).stdout.splitlines()
    return sum(1 for line in listed if line.split() and line.split()[0].isdigit() and int(line.split()[0]) != own
               and 'pgrep' not in line and 'measure_h' not in line)


def quantile(values, q):
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, int(q * len(ordered)))] if ordered else None


def spread(values, digits):
    if not values:
        return None
    return {'count': len(values), 'p50': round(quantile(values, .5), digits), 'p95': round(quantile(values, .95), digits),
            'p99': round(quantile(values, .99), digits), 'max': round(max(values), digits)}


def main_thread(path):
    """Largest sample count of each known frame in the first (main) thread of a `sample` report."""
    counts, inside = {}, False
    for line in path.read_text(errors='replace').splitlines():
        if re.match(r'\s+\d+ Thread_\d+', line):
            if inside:
                break
            inside = True
        elif inside:
            found = re.match(r'[\s+!:|]*(\d+)\s+(.+?)\s+\(in ', line)
            if found:
                for frame in FRAMES:
                    if frame in found.group(2):
                        counts[frame] = max(counts.get(frame, 0), int(found.group(1)))
    return counts


def polls(log_path, started_unix):
    lines = []
    for line in log_path.read_text(errors='replace').splitlines():
        if TRACE in line:   # libobs logs to the same stream from other threads
            try:
                poll = json.loads(line[line.index(TRACE) + len(TRACE):])
                poll['at_s'] = round(poll.pop('unix') - started_unix, 2)
                lines.append(poll)
            except (ValueError, KeyError):
                pass
    return lines


def first(lines, after, test_window):
    return next((round(l['at_s'] - after, 2) for l in lines
                 if l['applied'] and l['at_s'] >= after and l['test_window'] is test_window), None)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--label', required=True, help='name of this run; results go to var/h24-device-poll/<label>')
    parser.add_argument('--binary', type=pathlib.Path, default=ROOT / 'target/debug/motive')
    parser.add_argument('--seconds', type=float, default=180, help='time spent sending status')
    parser.add_argument('--burners', type=int, default=2 * os.cpu_count(), help='busy processes started as load')
    parser.add_argument('--interval', type=float, default=.25, help='pause between one reply and the next status')
    parser.add_argument('--late', type=float, default=1., help='sample the owner when a reply is pending this long')
    parser.add_argument('--samples', type=int, default=4, help='most samples taken in one run')
    parser.add_argument('--burner-band', choices=['default', 'background'], default='default',
                        help='priority band of the busy processes')
    parser.add_argument('--app-nap', choices=['default', 'off'], default='default',
                        help='off: this owner is not a candidate for App Nap')
    parser.add_argument('--background', action='store_true',
                        help='lower the owner to the background band (taskpolicy -b) once it answers')
    parser.add_argument('--max-status', type=float, help='exit 1 if any status round trip took longer than this')
    args = parser.parse_args()
    binary = args.binary.resolve()
    assert ROOT in binary.parents, 'The binary must be built in this checkout: it keeps its data under ./var'
    out = DATA / 'h24-device-poll' / args.label
    out.mkdir(parents=True, exist_ok=False)

    burners, owner, stop, watcher = [], None, threading.Event(), None
    report = {'label': args.label, 'binary': str(binary.relative_to(ROOT)),
              'binary_sha256': hashlib.sha256(binary.read_bytes()).hexdigest(),
              'commit': subprocess.run(['git', 'rev-parse', 'HEAD'], cwd=ROOT, capture_output=True, text=True).stdout.strip(),
              'cpu_count': os.cpu_count(), 'burners': args.burners, 'burner_band': args.burner_band,
              'app_nap': args.app_nap, 'background': args.background,
              'seconds': args.seconds, 'interval': args.interval,
              'load_average': {'before': [round(v, 2) for v in os.getloadavg()]}}
    status, devices, window = [], [], {}
    try:
        band = ['/usr/sbin/taskpolicy', '-b'] if args.burner_band == 'background' else []
        burners = [subprocess.Popen(band + [sys.executable, '-c', 'while True: pass']) for _ in range(args.burners)]
        time.sleep(5)   # let the load settle before the owner starts
        owner = Owner(binary, out, args.app_nap == 'off')
        report['ready_s'] = owner.ready_s
        report['other_motive_processes'] = {'start': neighbours(owner.pid)}
        report['thread_priority'] = {'ready': priorities(owner.pid)}
        if args.background:
            # Only the pid started above; it ends with the process.
            subprocess.run(['/usr/sbin/taskpolicy', '-b', '-p', str(owner.pid)], check=True)
            report['thread_priority']['background'] = priorities(owner.pid)
        watcher = threading.Thread(target=owner.watch, args=(args.late, args.samples, stop), daemon=True)
        watcher.start()
        loads, end = [], owner.started + owner.ready_s + args.seconds
        steps = [(1 / 3, 'open', True), (2 / 3, 'close', False)]
        next_devices, next_priority, observed = time.monotonic() + 10, time.monotonic(), []
        with (out / 'status.jsonl').open('x') as log:
            while time.monotonic() < end:
                reply, seconds = owner.once({'op': 'status'})
                entry = {'at_s': round(time.monotonic() - owner.started, 2), 'seconds': round(seconds, 4),
                         'ok': reply.get('ok') is True, 'code': (reply.get('error') or {}).get('code')}
                status.append(entry)
                log.write(json.dumps(entry) + '\n')
                log.flush()
                if sum(e['code'] == 'NO_REPLY' for e in status) >= 2:
                    report['abandoned'] = 'the owner stopped answering'
                    break
                loads.append(os.getloadavg()[0])
                if time.monotonic() >= next_priority:
                    seen = priorities(owner.pid)
                    if seen:
                        observed.append((round(time.monotonic() - owner.started, 1), seen['main'], seen['highest']))
                    next_priority = time.monotonic() + 5
                progress = 1 - (end - time.monotonic()) / args.seconds
                if steps and progress >= steps[0][0]:
                    _, name, wanted = steps.pop(0)
                    # A mutation: sent once, never repeated after a late reply.
                    reply, seconds = owner.once({'op': 'set_test_window', 'open': wanted})
                    window[name] = {'at_s': round(time.monotonic() - owner.started, 2), 'seconds': round(seconds, 3),
                                    'ok': reply.get('ok') is True}
                if time.monotonic() >= next_devices:
                    # The on-demand read stays synchronous on the owner; time it apart from status.
                    reply, seconds = owner.once({'op': 'devices'})
                    listed = (reply.get('devices') or {}).get('windows') or []
                    devices.append({'at_s': round(time.monotonic() - owner.started, 2), 'seconds': round(seconds, 3),
                                    'ok': reply.get('ok') is True, 'code': (reply.get('error') or {}).get('code'),
                                    'test_window': any(w.get('test') is True for w in listed)})
                    next_devices = time.monotonic() + 10
                time.sleep(args.interval)
        report['thread_priority']['end'] = priorities(owner.pid)
        # Priority 4 on every thread is the throttled band.
        report['thread_priority']['first_all_throttled_s'] = next((at for at, _, highest in observed if highest <= 4), None)
        report['thread_priority']['main_thread'] = [[at, main] for at, main, _ in observed]
        report['other_motive_processes']['end'] = neighbours(owner.pid)
        report['seconds_measured'] = round(time.monotonic() - owner.started - owner.ready_s, 1)
        report['load_average'].update({'during_1m_min': round(min(loads), 2), 'during_1m_max': round(max(loads), 2),
                                       'after': [round(v, 2) for v in os.getloadavg()]})
    finally:
        stop.set()
        if watcher:
            watcher.join(90)
        if owner:
            report['owner_exit'] = owner.stop()
        for burner in burners:   # only the pids started above
            burner.terminate()
        for burner in burners:
            burner.wait(10)

    times = [entry['seconds'] for entry in status]
    report['status'] = {**(spread(times, 4) or {}), 'timeouts': sum(e['code'] == 'TIMEOUT' for e in status),
                        'no_reply': sum(e['code'] == 'NO_REPLY' for e in status),
                        'not_ok': sum(not e['ok'] for e in status), 'over_100ms': sum(t > .1 for t in times),
                        'over_1s': sum(t > 1 for t in times), 'over_5s': sum(t >= 5 for t in times)}
    report['devices_command'] = devices
    report['test_window'] = window
    lines = polls(owner.log_path, owner.started_unix)
    if lines:
        applied = [l for l in lines if l['applied']]
        gaps = [b['at_s'] - a['at_s'] for a, b in zip(applied, applied[1:])]
        report['device_poll'] = {
            'received': len(lines), 'applied': len(applied),
            'seconds_between_applied': spread(gaps, 2),
            'owner_half_us': spread([l['owner_us'] for l in lines], 0),
            'worker_half_ms': spread([l['worker_ms'] for l in lines], 1),
            'test_window_listed_after_open_s': first(lines, window['open']['at_s'], True) if 'open' in window else None,
            'test_window_gone_after_close_s': first(lines, window['close']['at_s'], False) if 'close' in window else None,
            'last': lines[-1]}
    else:
        report['device_poll'] = None   # this binary does not report its polls
    for sample in owner.samples:
        path = out / sample['file']
        sample['main_thread'] = main_thread(path) if path.exists() else None
    report['samples'] = owner.samples
    (out / 'report.json').write_text(json.dumps(report, indent=2) + '\n')
    print(json.dumps(report, indent=2))
    if args.max_status is not None and (not times or max(times) > args.max_status or report['status']['not_ok']):
        sys.exit(1)


if __name__ == '__main__':
    main()
