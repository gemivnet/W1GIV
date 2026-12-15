#!/usr/bin/env python3
"""A W1GIV noise sweep from a Mac (or any Unix computer) plugged straight into the IC-7100's USB, so the shack PC and
the router can be switched off while it runs (the owner, 2026-12-15: "disable everything except the radio and the
power supply").

    python3 w1giv-noise-mac.py --site https://<your site> --label "PC and router off"
    python3 w1giv-noise-mac.py --list                 the serial ports it would try
    python3 w1giv-noise-mac.py --upload FILE.json     send a saved sweep to the site again

What it does, the same as the site's full scan (src/features/noise.ts) so the two compare: every 10 kHz inside the
HF bands and every 25 kHz between them, 1.8 to 30 MHz (1367 steps, about 9 minutes); preamp, attenuator and tuner off
for the readings (the tuner in bypass, as the site does); at each step two S-meter readings 80 ms apart after 200 ms,
the lower kept; converted to dB relative to S9 with Hamlib's own IC-7100 table, which the site's readings come from.
At the end the radio is put back as it was: frequency, mode, data mode, preamp and attenuator of every band touched,
tuner. The sweep is saved next to this script as JSON, then posted to the site; with no network yet (router off) it
keeps trying every 30 s for 2 hours, so switching things back on is all it needs.

It NEVER transmits: no command here keys the radio, and it waits (and does not retune) while the radio reports PTT.

Needs only Python 3 (no packages). The radio shows up as /dev/cu.SLAB_USBtoUART or /dev/cu.usbserial-*; if neither
appears with the radio on and plugged in, the Mac lacks the driver for the radio's USB serial chip.

CI-V: FE FE <radio 88> <controller E0> <cmd> [data] FD, 19200 baud (the radio's CI-V USB rate, as the PC uses).
"""
import argparse, datetime, glob, json, os, select, sys, termios, time, urllib.request

RADIO, CTRL = 0x88, 0xE0
BAUD = termios.B19200
SITE = os.environ.get('W1GIV_SITE')   # the site's address: --site or this; not kept in the public repo

# src/features/noise.ts HAM and scanPlan
HAM = [('160M', 1_800_000, 2_000_000), ('80M', 3_500_000, 4_000_000), ('60M', 5_330_000, 5_406_500), ('40M', 7_000_000, 7_300_000),
       ('30M', 10_100_000, 10_150_000), ('20M', 14_000_000, 14_350_000), ('17M', 18_068_000, 18_168_000), ('15M', 21_000_000, 21_450_000),
       ('12M', 24_890_000, 24_990_000), ('10M', 28_000_000, 29_700_000)]
DWELL, SECOND = 0.200, 0.080


def ham_band(hz):
    return next((b for b, lo, hi in HAM if lo <= hz <= hi), None)


def scan_plan(start=1_800_000, stop=30_000_000, in_band=10_000, between=25_000):
    out, f = [], start
    while f <= stop:
        out.append(f)
        nxt = f + (in_band if ham_band(f) else between)
        edge = next((lo for _, lo, _ in HAM if f < lo < nxt), None)
        f = edge if edge else nxt
    return out


# Hamlib rigs/icom/ic7100.c IC7100_STR_CAL: raw 0 = -54, 120 = 0 (S9), 241 = +60; straight lines between, held at the ends
STR_CAL = [(0, -54), (120, 0), (241, 60)]


def raw_to_db(raw):
    if raw <= STR_CAL[0][0]:
        return STR_CAL[0][1]
    for (r0, d0), (r1, d1) in zip(STR_CAL, STR_CAL[1:]):
        if raw <= r1:
            v = d0 + (raw - r0) * (d1 - d0) / (r1 - r0)
            return int(v + 0.5) if v >= 0 else -int(-v + 0.5)
    return STR_CAL[-1][1]


def bcd_freq(hz):
    """5 bytes, least significant pair first: 14.074000 MHz -> 00 40 07 14 00."""
    d = f'{hz:010d}'
    return bytes(int(d[i - 2]) << 4 | int(d[i - 1]) for i in range(10, 0, -2))


def freq_bcd(b):
    return int(''.join(f'{x >> 4}{x & 15}' for x in reversed(b[:5])))


def bcd_num(b):
    return int(''.join(f'{x >> 4}{x & 15}' for x in b))


class Radio:
    def __init__(self, path):
        self.fd = os.open(path, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
        a = termios.tcgetattr(self.fd)
        a[0] = 0; a[1] = 0; a[3] = 0
        a[2] = termios.CS8 | termios.CREAD | termios.CLOCAL
        a[4] = a[5] = BAUD
        termios.tcsetattr(self.fd, termios.TCSANOW, a)
        termios.tcflush(self.fd, termios.TCIOFLUSH)
        self.buf = b''

    def close(self):
        os.close(self.fd)

    def _frames(self, until):
        while time.monotonic() < until:
            r, _, _ = select.select([self.fd], [], [], max(0, until - time.monotonic()))
            if r:
                try:
                    self.buf += os.read(self.fd, 256)
                except BlockingIOError:
                    pass
            while True:
                s = self.buf.find(b'\xfe\xfe')
                if s < 0:
                    self.buf = self.buf[-1:]
                    break
                e = self.buf.find(b'\xfd', s)
                if e < 0:
                    self.buf = self.buf[s:]
                    break
                f, self.buf = self.buf[s + 2:e], self.buf[e + 1:]
                if len(f) >= 3:
                    yield f

    def ask(self, cmd, data=b'', timeout=0.5, tries=3):
        """Send one command; the radio's answer (cmd and data) or None. Echoes and broadcasts are skipped."""
        frame = bytes([0xFE, 0xFE, RADIO, CTRL]) + bytes(cmd) + data + b'\xfd'
        for _ in range(tries):
            termios.tcflush(self.fd, termios.TCIFLUSH)
            self.buf = b''
            os.write(self.fd, frame)
            for f in self._frames(time.monotonic() + timeout):
                if f[0] == CTRL and f[1] == RADIO:
                    return f[2:]
        return None

    def ok(self, cmd, data=b''):
        r = self.ask(cmd, data)
        return r is not None and r[:1] == b'\xfb'

    def read(self, cmd):
        """Data after the echoed command bytes, or None (refused, or no answer)."""
        r = self.ask(cmd)
        if r is None or r[:1] in (b'\xfa', b'\xfb') or r[:len(cmd)] != bytes(cmd):
            return None
        return r[len(cmd):]

    # the commands used
    def freq(self):
        d = self.read([0x03]); return freq_bcd(d) if d and len(d) >= 5 else None
    def set_freq(self, hz): return self.ok([0x05], bcd_freq(hz))
    def mode(self):
        d = self.read([0x04]); return (d[0], d[1] if len(d) > 1 else 1) if d else None
    def set_mode(self, m, filt): return self.ok([0x06], bytes([m, filt]))
    def data_mode(self):
        d = self.read([0x1A, 0x06]); return (d[0], d[1] if len(d) > 1 else 0) if d else None
    def set_data_mode(self, on, filt): return self.ok([0x1A, 0x06], bytes([on, filt if on else 0]))
    def preamp(self):
        d = self.read([0x16, 0x02]); return d[0] if d else None
    def set_preamp(self, v): return self.ok([0x16, 0x02], bytes([v]))
    def att(self):
        d = self.read([0x11]); return d[0] if d else None
    def set_att(self, v): return self.ok([0x11], bytes([v]))
    def tuner(self):
        d = self.read([0x1C, 0x01]); return d[0] if d else None
    def set_tuner(self, v): return self.ok([0x1C, 0x01], bytes([v]))
    def ptt(self):
        d = self.read([0x1C, 0x00]); return d[0] if d else None
    def smeter(self):
        d = self.read([0x15, 0x02]); return bcd_num(d[:2]) if d and len(d) >= 2 else None


def ports():
    return sorted(set(glob.glob('/dev/cu.SLAB_USBtoUART*') + glob.glob('/dev/cu.usbserial*') + glob.glob('/dev/ttyUSB*')))


def find_radio(path=None):
    for p in [path] if path else ports():
        try:
            r = Radio(p)
        except OSError as e:
            print(f'{p}: {e}')
            continue
        if r.freq() is not None:
            return r, p
        r.close()
        print(f'{p}: no IC-7100 answered at 19200 baud')
    return None, None


def say(*a):
    print(*a, flush=True)


def sweep(r, plan, label, out_dir, now=time.time, wait_tx=300):
    started = datetime.datetime.now(datetime.timezone.utc)
    before = {'freq': r.freq(), 'mode': r.mode(), 'data': r.data_mode(), 'preamp': r.preamp(), 'att': r.att(), 'tuner': r.tuner()}
    say(f"radio at {before['freq']} Hz; preamp {before['preamp']}, attenuator {before['att']}, tuner {before['tuner']}")
    touched = {}            # band -> (preamp, att) the radio had stored for it
    points, last_band, held = [], 'start', None
    try:
        if before['mode'] and before['mode'][0] != 0x01:
            r.set_mode(0x01, before['mode'][1])          # USB, the radio's filter kept
        if before['data'] is not None and before['data'][0] != 1:
            r.set_data_mode(1, (before['mode'] or (0, 1))[1])
        if before['tuner']:
            r.set_tuner(0)
        bypassed = r.tuner() == 0 if before['tuner'] is not None else None
        i = 0
        while i < len(plan):
            p = r.ptt()
            if p != 0:
                held = held or now()
                if now() - held > wait_tx:
                    raise RuntimeError('the radio reported transmit (or no PTT answer) for 5 minutes: stopped')
                time.sleep(0.3); continue
            held = None
            hz = plan[i]
            r.set_freq(hz)
            b = ham_band(hz)
            if b != last_band:
                last_band = b
                pa, at = r.preamp(), r.att()
                if b not in touched:
                    touched[b] = (pa, at)
                if pa:
                    r.set_preamp(0)
                if at:
                    r.set_att(0)
            time.sleep(DWELL)
            a = r.smeter(); time.sleep(SECOND); c = r.smeter()
            if r.ptt() != 0:
                continue
            vals = [v for v in (a, c) if v is not None]
            if vals:
                points.append({'hz': hz, 'db': raw_to_db(min(vals))})
            i += 1
            if i % 100 == 0 or i == len(plan):
                say(f'{i} of {len(plan)}  {hz / 1e6:.3f} MHz  {points[-1]["db"] if points else "?"} dB')
    finally:
        # each band touched gets its own preamp and attenuator back, then the frequency, mode and tuner
        for b, (pa, at) in touched.items():
            if not pa and not at:
                continue
            lo = next(lo for n, lo, _ in HAM if n == b) if b else None
            if lo and r.ptt() == 0:
                r.set_freq(lo)
                if pa: r.set_preamp(pa)
                if at: r.set_att(at)
        if before['freq'] and r.ptt() == 0:
            r.set_freq(before['freq'])
            if before['mode']:
                r.set_mode(*before['mode'])
            if before['data']:
                r.set_data_mode(*before['data'])
            if before['preamp'] is not None: r.set_preamp(before['preamp'])
            if before['att'] is not None: r.set_att(before['att'])
            if before['tuner']: r.set_tuner(before['tuner'])
        say('radio put back as it was')
    finished = datetime.datetime.now(datetime.timezone.utc)
    res = {'started': started.isoformat(), 'finished': finished.isoformat(), 'label': label, 'mode': 'PKTUSB',
           'passband': 3000, 'preampBefore': before['preamp'], 'attBefore': before['att'],
           'tunerBefore': None if before['tuner'] is None else str(before['tuner']), 'bypassed': bypassed, 'points': points}
    path = os.path.join(out_dir, f"w1giv-noise-{started.strftime('%Y%m%d-%H%M%S')}.json")
    with open(path, 'w') as f:
        json.dump(res, f)
    say(f'saved {len(points)} readings to {path}')
    return res, path


def upload(res, site, keep_trying=7200, every=30):
    url = site.rstrip('/') + '/api/noise/import'
    body = json.dumps(res).encode()
    t0 = time.time()
    while True:
        try:
            req = urllib.request.Request(url, data=body, method='POST', headers={'Content-Type': 'application/json', 'X-W1GIV': '1'})
            with urllib.request.urlopen(req, timeout=20) as r:
                ans = json.loads(r.read().decode())
            say(f"on the site as scan {ans['id']}{' (it was there already)' if ans.get('again') else ''}: {site.rstrip('/')}/noise")
            return ans
        except Exception as e:      # no network yet: the router may still be off
            if time.time() - t0 > keep_trying:
                say(f'could not reach the site ({e}); send it later with --upload')
                return None
            say(f'site not reachable yet ({e.__class__.__name__}); trying again in {every} s')
            time.sleep(every)


def main(argv=None):
    ap = argparse.ArgumentParser(description='W1GIV noise sweep over the IC-7100 USB, receive only')
    ap.add_argument('--label', default='From the Mac', help='what was off or on, shown on the site')
    ap.add_argument('--port', help='serial port (default: try each USB serial port)')
    ap.add_argument('--site', default=SITE)
    ap.add_argument('--list', action='store_true')
    ap.add_argument('--upload', metavar='FILE')
    ap.add_argument('--no-upload', action='store_true')
    a = ap.parse_args(argv)
    if not a.site and not a.list and not a.no_upload:
        ap.error('--site https://<your site> (or W1GIV_SITE), or --no-upload')
    if a.list:
        for p in ports(): say(p)
        return 0
    if a.upload:
        with open(a.upload) as f:
            return 0 if upload(json.load(f), a.site) else 1
    r, p = find_radio(a.port)
    if not r:
        say('no IC-7100 found: is it on, plugged into this computer, and is CI-V USB at 19200?')
        return 1
    say(f'IC-7100 on {p}; sweeping 1.8 to 30 MHz, about 9 minutes, receive only')
    try:
        res, _ = sweep(r, scan_plan(), a.label, os.path.dirname(os.path.abspath(__file__)))
    finally:
        r.close()
    if not a.no_upload:
        upload(res, a.site)
    return 0


if __name__ == '__main__':
    sys.exit(main())
