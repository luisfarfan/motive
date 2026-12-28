"""Loopback SRT and WHIP receivers for H23, over the libraries already in .deps.

Neither the host ffmpeg nor its tools can receive SRT or WHIP, so these bind the
C APIs of the pinned libsrt and libdatachannel. They listen on 127.0.0.1 only
and write exactly what arrives; ffprobe/ffmpeg judge the media afterwards.
"""
import ctypes as C
import http.server
import pathlib
import re
import signal
import socket
import struct
import subprocess
import threading
import time

ROOT = pathlib.Path(__file__).resolve().parents[1]
LIBS = ROOT / '.deps/OBS.app/Contents/Frameworks'


def library(name):
    for dependency in ('libmbedcrypto', 'libmbedx509', 'libmbedtls'):
        C.CDLL(str(LIBS / f'{dependency}.dylib'), mode=C.RTLD_GLOBAL)
    return C.CDLL(str(LIBS / f'{name}.dylib'))


def free_port(kind=socket.SOCK_STREAM):
    with socket.socket(socket.AF_INET, kind) as s:
        s.bind(('127.0.0.1', 0))
        return s.getsockname()[1]


class SrtReceiver:
    """One listener, one caller. `path` receives the raw MPEG-TS payload."""
    STREAMID, PASSPHRASE = 46, 26

    def __init__(self, path, passphrase=None):
        self.path, self.port = pathlib.Path(path), free_port(socket.SOCK_DGRAM)
        self.bytes, self.stream_id, self.ended = 0, None, None
        self.lib = library('libsrt')
        self.lib.srt_getlasterror_str.restype = C.c_char_p
        assert self.lib.srt_startup() >= 0
        self.listener = self.lib.srt_create_socket()
        if passphrase:
            value = passphrase.encode()
            self._check(self.lib.srt_setsockflag(self.listener, self.PASSPHRASE, value, len(value)))
        address = struct.pack('BB', 16, socket.AF_INET) + struct.pack('>H', self.port) + bytes([127, 0, 0, 1]) + bytes(8)
        self._check(self.lib.srt_bind(self.listener, address, len(address)))
        self._check(self.lib.srt_listen(self.listener, 1))
        self.thread = threading.Thread(target=self._run, daemon=True)
        self.thread.start()

    def _check(self, code):
        assert code != -1, self.lib.srt_getlasterror_str()

    def _run(self):
        peer = self.peer = self.lib.srt_accept(self.listener, None, None)
        if peer == -1:
            return
        value, size = C.create_string_buffer(513), C.c_int(512)
        if self.lib.srt_getsockflag(peer, self.STREAMID, value, C.byref(size)) == 0:
            self.stream_id = value.raw[:size.value].decode()
        buffer = C.create_string_buffer(1500)
        with self.path.open('wb') as output:
            while (count := self.lib.srt_recvmsg(peer, buffer, len(buffer))) > 0:
                output.write(buffer.raw[:count])
                self.bytes += count
        self.ended = self.lib.srt_getlasterror_str().decode()
        self.lib.srt_close(peer)

    def abort(self):
        self.lib.srt_close(self.peer)
        self.lib.srt_close(self.listener)

    def close(self, timeout=8):
        """Waits for the sender to finish, then stops listening."""
        self.thread.join(timeout)
        finished = not self.thread.is_alive()
        self.lib.srt_close(self.listener)
        return finished


class Configuration(C.Structure):
    _fields_ = [('ice_servers', C.c_void_p), ('ice_count', C.c_int), ('proxy', C.c_char_p),
                ('bind_address', C.c_char_p), ('certificate', C.c_int), ('policy', C.c_int),
                ('ice_tcp', C.c_bool), ('udp_mux', C.c_bool), ('no_auto', C.c_bool), ('force_media', C.c_bool),
                ('port_begin', C.c_uint16), ('port_end', C.c_uint16), ('mtu', C.c_int), ('max_message', C.c_int)]


TRACK = C.CFUNCTYPE(None, C.c_int, C.c_int, C.c_void_p)
MESSAGE = C.CFUNCTYPE(None, C.c_int, C.POINTER(C.c_char), C.c_int, C.c_void_p)
GATHERING = C.CFUNCTYPE(None, C.c_int, C.c_int, C.c_void_p)


class WhipReceiver:
    """HTTP offer/answer on /live. Decrypted RTP goes over loopback UDP to ffmpeg,
    which depacketizes and stores it without transcoding."""

    def __init__(self, path, token=None):
        self.path, self.token = pathlib.Path(path), token
        self.lib = library('libdatachannel')
        self.video_frames = self.audio_packets = 0
        self.video_times = []  # 90 kHz RTP timestamps, before ffmpeg sees them
        self.audio_times = []  # 48 kHz
        self.offer = self.authorization = self.ffmpeg = None
        self.deleted = threading.Event()
        self.gathered = threading.Event()
        self.udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.callbacks, self.tracks = [], {}
        outer = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_POST(self):
                body = self.rfile.read(int(self.headers['Content-Length'])).decode()
                outer.authorization = self.headers.get('Authorization')
                if outer.token and outer.authorization != f'Bearer {outer.token}':
                    self.send_response(401)
                    self.send_header('Content-Length', '0')
                    self.end_headers()
                    return
                answer = outer.negotiate(body).encode()
                self.send_response(201)
                self.send_header('Content-Type', 'application/sdp')
                self.send_header('Location', '/live/session')
                self.send_header('Content-Length', str(len(answer)))
                self.end_headers()
                self.wfile.write(answer)

            def do_DELETE(self):
                self.send_response(200)
                self.send_header('Content-Length', '0')
                self.end_headers()
                outer.deleted.set()

        self.server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        self.port = self.server.server_port
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def negotiate(self, offer):
        self.offer = offer
        media, sdp = {}, ['v=0', 'o=- 0 0 IN IP4 127.0.0.1', 's=h23', 'c=IN IP4 127.0.0.1', 't=0 0']
        for section in re.split(r'(?m)^(?=m=)', offer)[1:]:
            kind, payload = re.match(r'm=(\w+) \d+ \S+ (\d+)', section).groups()
            while (port := free_port(socket.SOCK_DGRAM)) % 2:
                pass
            media[int(payload)] = (kind, port)
            sdp += [f'm={kind} {port} RTP/AVP {payload}']
            sdp += re.findall(rf'(?m)^(a=(?:rtpmap|fmtp):{payload} .*?)\r?$', section)
        description = self.path.with_suffix('.sdp')
        description.write_text('\n'.join(sdp) + '\n')
        self.ffmpeg = subprocess.Popen(
            ['ffmpeg', '-nostdin', '-y', '-v', 'warning', '-protocol_whitelist', 'file,udp,rtp',
             '-i', str(description), '-map', '0', '-c', 'copy', str(self.path)],
            stderr=self.path.with_suffix('.log').open('w'))
        time.sleep(.7)  # ffmpeg must own its ports before the first keyframe

        @MESSAGE
        def message(_track, data, size, _):
            if size < 12:
                return
            packet = data[:size]
            kind = packet[1]
            if 200 <= kind <= 206:  # RTCP sender reports give ffmpeg one clock
                ssrc = packet[4:8]
                if ssrc in self.tracks:
                    self.udp.sendto(packet, ('127.0.0.1', self.tracks[ssrc] + 1))
                return
            name, port = media[kind & 127]
            self.tracks[packet[8:12]] = port
            if name == 'video':
                if kind >> 7:  # the marker bit closes a frame
                    self.video_frames += 1
                    self.video_times.append(int.from_bytes(packet[4:8], 'big'))
            else:
                self.audio_packets += 1
                self.audio_times.append(int.from_bytes(packet[4:8], 'big'))
            self.udp.sendto(packet, ('127.0.0.1', port))

        @TRACK
        def track(_peer, identifier, _):
            self.lib.rtcSetMessageCallback(identifier, message)

        @GATHERING
        def gathering(_peer, state, _):
            if state == 2:
                self.gathered.set()

        self.callbacks = [message, track, gathering]
        configuration = Configuration(bind_address=b'127.0.0.1')
        self.peer = self.lib.rtcCreatePeerConnection(C.byref(configuration))
        assert self.peer >= 0
        self.lib.rtcSetTrackCallback(self.peer, track)
        self.lib.rtcSetGatheringStateChangeCallback(self.peer, gathering)
        assert self.lib.rtcSetRemoteDescription(self.peer, offer.encode(), b'offer') >= 0
        assert self.gathered.wait(5), 'ICE gathering'
        answer = C.create_string_buffer(65536)
        assert self.lib.rtcGetLocalDescription(self.peer, answer, len(answer)) > 0
        return answer.value.decode()

    def largest_gap_ms(self):
        pairs = zip(self.video_times, self.video_times[1:])
        return round(max((b - a) % 2**32 for a, b in pairs) / 90, 1)

    def close(self, timeout=10):
        """Waits for the sender's DELETE, then finalises the file."""
        finished = self.deleted.wait(timeout)
        self.server.shutdown()
        if self.ffmpeg:
            time.sleep(.3)
            # One signal only: a second one would lose the trailer. ffmpeg may
            # still wait up to 10 s for more RTP before it finishes the file.
            self.ffmpeg.send_signal(signal.SIGINT)
            self.ffmpeg.wait(timeout=16)
            self.lib.rtcDeletePeerConnection(self.peer)
        return finished
