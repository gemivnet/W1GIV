"""One CI-V bus (an Icom CT-17 or any USB CI-V cable) shared by several old Icom radios, each served to W1GIV as
its own rigctld on a TCP port of its own.

    python w1giv-civ-bus.py <config.json>            run (waits for the COM port, reopens it when it comes back)
    python w1giv-civ-bus.py <config.json> --probe    ask every configured radio for its frequency once, then exit

Config (on the PC, not in the repo):
    {"port": "COM9", "baud": 1200, "listen": "0.0.0.0",
     "radios": [{"model": "IC-R7100", "tcp": 4539}, {"model": "IC-275", "tcp": 4534, "address": "10"}]}

Why one program: only one program can hold a COM port, and rigctld drives one radio per process. CI-V is a single
shared wire, so every radio hears every frame and answers only frames sent to its own address. Old Icoms keep their
default addresses (MODELS below, from Hamlib's icom drivers), which all differ, so they can share the bus as long as
CI-V transceive is off on each one (with it on, a radio announces its frequency changes and others may follow).

The rigctld side speaks what W1GIV's client sends: the extended form ("+f" -> "get_freq:\\nFrequency: N\\nRPRT 0\\n").
Supported: f F m M V E G (FROM_VFO, TO_VFO), l STRENGTH (radios with a CI-V S-meter), t (always 0). Everything else
answers RPRT -11 (not available), which W1GIV remembers and stops asking. Nothing here can transmit: there is no
PTT command on these radios' CI-V, and T answers -11.

CI-V framing: FE FE <to> <from> <cmd> [data] FD; the controller is E0. On a one-wire bus the controller hears its own
frames back (the echo), which is skipped. FB = ok, FA = refused, FC = a collision (sent again).
"""
import json, os, random, socket, socketserver, sys, threading, time

CONTROLLER = 0xE0

# Hamlib rigs/icom: default CI-V address, frequency bytes (4 = "731 mode"), S-meter over CI-V (15 02)
MODELS = {
    'IC-735': {'address': 0x04, 'freq_bytes': 4, 'smeter': False},
    'IC-275': {'address': 0x10, 'freq_bytes': 5, 'smeter': False},
    'IC-375': {'address': 0x12, 'freq_bytes': 5, 'smeter': False},
    'IC-475': {'address': 0x14, 'freq_bytes': 5, 'smeter': False},
    'IC-575': {'address': 0x16, 'freq_bytes': 5, 'smeter': False},
    'IC-1275': {'address': 0x18, 'freq_bytes': 5, 'smeter': False},
    'IC-R7000': {'address': 0x08, 'freq_bytes': 5, 'smeter': False},
    'IC-R7100': {'address': 0x34, 'freq_bytes': 5, 'smeter': True},
}
MODE_TO_CIV = {'LSB': 0x00, 'USB': 0x01, 'AM': 0x02, 'CW': 0x03, 'RTTY': 0x04, 'FM': 0x05, 'WFM': 0x06, 'CWR': 0x07, 'RTTYR': 0x08}
CIV_TO_MODE = {v: k for k, v in MODE_TO_CIV.items()}


def log(*a):
    print(time.strftime('%Y-%m-%d %H:%M:%S'), *a, flush=True)


def to_bcd_le(value, nbytes):
    """CI-V frequency: BCD, least significant byte first (14.074 MHz, 5 bytes -> 00 40 07 14 00)."""
    digits = str(int(value)).rjust(nbytes * 2, '0')
    if len(digits) > nbytes * 2:
        raise ValueError(f'{value} does not fit in {nbytes} BCD bytes')
    out = bytearray()
    for i in range(nbytes):
        pair = digits[len(digits) - 2 * (i + 1):len(digits) - 2 * i]
        out.append((int(pair[0]) << 4) | int(pair[1]))
    return bytes(out)


def from_bcd_le(data):
    n = 0
    for b in reversed(data):
        hi, lo = b >> 4, b & 0x0F
        if hi > 9 or lo > 9:
            raise ValueError(f'not BCD: {data.hex()}')
        n = n * 100 + hi * 10 + lo
    return n


def to_bcd_be(value, nbytes):
    return bytes(reversed(to_bcd_le(value, nbytes)))


def from_bcd_be(data):
    return from_bcd_le(bytes(reversed(data)))


def smeter_db(raw):
    """Icom's usual meter scale (0 = S0, 120 = S9, 241 = S9+60) as dB over S9. Approximate: the R7100's own
    calibration is not published (Hamlib: UNKNOWN_IC_STR_CAL)."""
    raw = max(0, min(255, raw))
    return round(-54 + raw * 54 / 120) if raw <= 120 else round((raw - 120) * 60 / 121)


class CivError(Exception):
    def __init__(self, msg, code=-5):
        super().__init__(msg); self.code = code


class Bus:
    """The serial port and one CI-V exchange at a time."""

    def __init__(self, opener, timeout=0.6, retries=2):
        self.opener, self.timeout, self.retries = opener, timeout, retries
        self.port = None
        self.lock = threading.Lock()
        self.buf = bytearray()

    def _port(self):
        if self.port is None:
            self.port = self.opener()
            self.buf.clear()
            log('bus open')
        return self.port

    def close(self):
        if self.port is not None:
            try: self.port.close()
            except Exception: pass
        self.port = None

    def _frames(self, deadline):
        """Yield whole frames (bytes from FE FE to FD) until the deadline."""
        p = self._port()
        while time.monotonic() < deadline:
            while True:
                start = self.buf.find(b'\xfe\xfe')
                if start < 0:
                    del self.buf[:max(0, len(self.buf) - 1)]; break
                if start: del self.buf[:start]
                end = self.buf.find(b'\xfd', 2)
                if end < 0: break
                frame = bytes(self.buf[:end + 1]); del self.buf[:end + 1]
                while frame.startswith(b'\xfe\xfe\xfe'): frame = frame[1:]  # extra preamble bytes
                if b'\xfc' in frame[2:-1]: yield b'COLLISION'; continue
                yield frame
            chunk = p.read(64)
            if chunk: self.buf.extend(chunk)

    def exchange(self, address, payload):
        """Send `payload` (cmd + data) to `address`; return the radio's reply payload (cmd + data, or b'\\xfb')."""
        frame = bytes([0xFE, 0xFE, address, CONTROLLER]) + bytes(payload) + b'\xfd'
        with self.lock:
            last = 'no answer'
            for attempt in range(self.retries + 1):
                try:
                    p = self._port()
                    p.reset_input_buffer(); self.buf.clear()
                    p.write(frame)
                    for f in self._frames(time.monotonic() + self.timeout):
                        if f == b'COLLISION':
                            last = 'collision on the bus'; break
                        if f == frame:
                            continue  # our own echo
                        to, frm, body = f[2], f[3], f[4:-1]
                        if to == CONTROLLER and frm == address:
                            if body == b'\xfa':
                                raise CivError(f'radio {address:02X}h refused {bytes(payload).hex()}', -9)
                            return body
                        # anything else: another radio's broadcast (transceive) or chatter; ignore
                except CivError:
                    raise
                except Exception as e:  # the port went away (adapter unplugged)
                    last = f'serial port: {e}'
                    self.close()
                time.sleep(0.05 + random.random() * 0.1)
            raise CivError(f'radio {address:02X}h: {last}', -5)


class Radio:
    def __init__(self, bus, model, address=None):
        if model not in MODELS:
            raise SystemExit(f'unknown model {model}: one of {", ".join(MODELS)}')
        m = MODELS[model]
        self.bus, self.model = bus, model
        self.address = int(address, 16) if isinstance(address, str) else (address or m['address'])
        self.freq_bytes, self.has_smeter = m['freq_bytes'], m['smeter']

    def _ask(self, payload, expect):
        body = self.bus.exchange(self.address, payload)
        if not body.startswith(bytes([expect])):
            raise CivError(f'radio {self.address:02X}h answered {body.hex()} to {bytes(payload).hex()}', -8)
        return body[1:]

    def _do(self, payload):
        body = self.bus.exchange(self.address, payload)
        if body != b'\xfb':
            raise CivError(f'radio {self.address:02X}h answered {body.hex()} to {bytes(payload).hex()}', -8)

    def get_freq(self):
        return from_bcd_le(self._ask([0x03], 0x03)[:self.freq_bytes])

    def set_freq(self, hz):
        if self.model == 'IC-R7000': hz %= 1_000_000_000  # above 1 GHz the R7000 uses a front-panel switch (Hamlib)
        self._do([0x05, *to_bcd_le(hz, self.freq_bytes)])

    def get_mode(self):
        d = self._ask([0x04], 0x04)
        return CIV_TO_MODE.get(d[0], 'FM') if d else 'FM'

    def set_mode(self, mode):
        m = MODE_TO_CIV.get(mode.upper())
        if m is None: raise CivError(f'mode {mode} not on this radio', -1)
        self._do([0x06, m])

    def vfo_mode(self):
        try: self._do([0x07])
        except CivError as e:
            if e.code != -9: raise
            self._do([0x07, 0x00])

    def select_memory(self, ch):
        try: self._do([0x08, *to_bcd_be(ch, 2)])
        except CivError as e:
            if e.code != -9 or ch > 99: raise
            self._do([0x08, *to_bcd_be(ch, 1)])

    def strength(self):
        if not self.has_smeter: raise CivError('no S-meter over CI-V', -11)
        d = self._ask([0x15, 0x02], 0x15)
        return smeter_db(from_bcd_be(d[1:3]))


def handle_line(radio, line):
    """One rigctld command line -> the reply text."""
    ext = line.startswith('+')
    if ext: line = line[1:]
    parts = line.split()
    if not parts: return ''
    c, a = parts[0], parts[1:]

    def ok(name, body=''):
        if not ext: return body.split(': ', 1)[-1] if body else 'RPRT 0\n'
        head = f'{name}: {" ".join(a)}' if a else f'{name}:'
        return f'{head}\n{body}RPRT 0\n'

    def fail(code):
        return f'{c}:\nRPRT {code}\n' if ext else f'RPRT {code}\n'

    try:
        if c in ('f', '\\get_freq'): return ok('get_freq', f'Frequency: {radio.get_freq()}\n')
        if c in ('F', '\\set_freq'): radio.set_freq(int(float(a[0]))); return ok('set_freq')
        if c in ('m', '\\get_mode'): return ok('get_mode', f'Mode: {radio.get_mode()}\nPassband: 0\n')
        if c in ('M', '\\set_mode'): radio.set_mode(a[0]); return ok('set_mode')
        if c in ('V', '\\set_vfo') and a and a[0] in ('VFOA', 'VFO', 'currVFO'): radio.vfo_mode(); return ok('set_vfo')
        if c in ('E', '\\set_mem'): radio.select_memory(int(a[0])); return ok('set_mem')
        if c in ('G', '\\vfo_op') and a and a[0] == 'FROM_VFO': radio._do([0x09]); return ok('vfo_op')
        if c in ('G', '\\vfo_op') and a and a[0] == 'TO_VFO': radio._do([0x0A]); return ok('vfo_op')
        if c in ('l', '\\get_level') and a and a[0] == 'STRENGTH': return ok('get_level', f'{radio.strength()}\n')
        if c in ('t', '\\get_ptt'): return ok('get_ptt', 'PTT: 0\n')
        if c in ('q', 'Q', '\\quit'): return None
        return fail(-11)
    except CivError as e:
        return fail(e.code)
    except (ValueError, IndexError):
        return fail(-1)


def serve(radio, host, port):
    class H(socketserver.StreamRequestHandler):
        def handle(self):
            for raw in self.rfile:
                reply = handle_line(radio, raw.decode('ascii', 'replace').strip())
                if reply is None: break
                self.wfile.write(reply.encode())

    class S(socketserver.ThreadingTCPServer):
        allow_reuse_address = True
        daemon_threads = True

    srv = S((host, port), H)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    log(f'{radio.model} at {radio.address:02X}h on tcp {host}:{port}')
    return srv


def main(argv):
    if len(argv) < 2: raise SystemExit(__doc__)
    cfg = json.load(open(argv[1]))

    def opener():
        import serial  # pyserial
        return serial.serial_for_url(cfg['port'], baudrate=int(cfg.get('baud', 1200)), timeout=0.05)

    bus = Bus(opener)
    radios = [(Radio(bus, r['model'], r.get('address')), int(r['tcp'])) for r in cfg['radios']]
    if '--probe' in argv:
        for radio, _ in radios:
            try: log(f'{radio.model} {radio.address:02X}h: {radio.get_freq()} Hz, {radio.get_mode()}')
            except CivError as e: log(f'{radio.model} {radio.address:02X}h: {e}')
        return
    for radio, port in radios: serve(radio, cfg.get('listen', '0.0.0.0'), port)
    while True:  # the bus opens on first use and reopens after the adapter comes back
        time.sleep(3600)


if __name__ == '__main__':
    main(sys.argv)
