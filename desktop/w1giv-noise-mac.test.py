"""Tests for w1giv-noise-mac.py on a simulated IC-7100 (a pseudo-terminal answering CI-V). Run: python3 -I this file."""
import importlib.util, json, os, pty, sys, tempfile, threading, time, tty, unittest

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location('mac', os.path.join(HERE, 'w1giv-noise-mac.py'))
mac = importlib.util.module_from_spec(spec); spec.loader.exec_module(mac)


class FakeRadio:
    """An IC-7100 at address 88: frequency, mode, data mode, per-band preamp/att, tuner, PTT, S-meter."""

    def __init__(self, echo=False, ptt_for=0):
        self.master, slave = pty.openpty()
        tty.setraw(slave)
        self.path = os.ttyname(slave)
        self.freq, self.mode, self.data = 14_074_000, (0x01, 0x01), (1, 1)
        self.band_pre = {'20M': 0, '40M': 2}      # the radio keeps the preamp per band
        self.band_att = {'15M': 0x12}
        self.tuner, self.echo, self.ptt_for = 1, echo, ptt_for
        self.sent, self.keyed = [], False
        self.stop = False
        threading.Thread(target=self.run, daemon=True).start()

    def band(self):
        return mac.ham_band(self.freq)

    def answer(self, data):
        os.write(self.master, bytes([0xFE, 0xFE, 0xE0, 0x88]) + bytes(data) + b'\xfd')

    def run(self):
        buf = b''
        while not self.stop:
            try:
                buf += os.read(self.master, 256)
            except OSError:
                return
            while b'\xfd' in buf:
                s = buf.find(b'\xfe\xfe'); e = buf.find(b'\xfd', s)
                f, buf = buf[s + 2:e], buf[e + 1:]
                if self.echo:
                    os.write(self.master, b'\xfe\xfe' + f + b'\xfd')
                if f[0] != 0x88:
                    continue
                self.handle(list(f[2:]))

    def handle(self, c):
        self.sent.append(c)
        ok, b = [0xFB], self.band()
        if c[0] == 0x03: self.answer([0x03] + list(mac.bcd_freq(self.freq)))
        elif c[0] == 0x05: self.freq = mac.freq_bcd(bytes(c[1:6])); self.answer(ok)
        elif c[0] == 0x04: self.answer([0x04, *self.mode])
        elif c[0] == 0x06: self.mode = (c[1], c[2]); self.answer(ok)
        elif c[:2] == [0x1A, 0x06] and len(c) == 2: self.answer([0x1A, 0x06, *self.data])
        elif c[:2] == [0x1A, 0x06]: self.data = (c[2], c[3]); self.answer(ok)
        elif c[:2] == [0x16, 0x02] and len(c) == 2: self.answer([0x16, 0x02, self.band_pre.get(b, 0)])
        elif c[:2] == [0x16, 0x02]: self.band_pre[b] = c[2]; self.answer(ok)
        elif c == [0x11]: self.answer([0x11, self.band_att.get(b, 0)])
        elif c[0] == 0x11: self.band_att[b] = c[1]; self.answer(ok)
        elif c == [0x1C, 0x01]: self.answer([0x1C, 0x01, self.tuner])
        elif c[:2] == [0x1C, 0x01]: self.tuner = c[2]; self.answer(ok)
        elif c == [0x1C, 0x00]:
            on = self.ptt_for > 0
            self.ptt_for -= 1
            self.answer([0x1C, 0x00, 1 if on else 0])
        elif c[:2] == [0x1C, 0x00]: self.keyed = True; self.answer(ok)
        elif c == [0x15, 0x02]:
            raw = 120 if self.band_pre.get(b) else 60       # a preamp left on would read high
            self.answer([0x15, 0x02, raw // 100, (raw // 10 % 10) << 4 | raw % 10])
        else: self.answer([0xFA])


class Tests(unittest.TestCase):
    def test_plan_matches_the_site(self):
        p = mac.scan_plan()
        self.assertEqual(len(p), 1367)          # the site's scan: 1367 steps
        self.assertEqual((p[0], p[-1]), (1_800_000, 29_985_000))
        self.assertIn(14_000_000, p); self.assertIn(5_330_000, p)

    def test_hamlib_table(self):
        self.assertEqual([mac.raw_to_db(x) for x in (0, 60, 120, 181, 241, 255)], [-54, -27, 0, 30, 60, 60])

    def test_bcd(self):
        self.assertEqual(mac.bcd_freq(14_074_000).hex(), '0040071400')
        self.assertEqual(mac.freq_bcd(bytes.fromhex('0040071400')), 14_074_000)

    def run_sweep(self, radio, plan):
        r = mac.Radio(radio.path)
        with tempfile.TemporaryDirectory() as d:
            res, path = mac.sweep(r, plan, 'test', d)
            saved = json.load(open(path))
        r.close(); radio.stop = True
        return res, saved

    def test_sweep_reads_with_preamp_off_and_puts_everything_back(self):
        radio = FakeRadio(echo=True)
        plan = [7_000_000, 7_010_000, 14_000_000, 14_010_000, 21_000_000, 21_010_000]
        res, saved = self.run_sweep(radio, plan)
        self.assertEqual(res, saved)
        self.assertEqual([p['hz'] for p in res['points']], plan)
        self.assertTrue(all(p['db'] == -27 for p in res['points']), 'every reading with the preamp off')
        self.assertEqual(radio.freq, 14_074_000)
        self.assertEqual((radio.mode, radio.data, radio.tuner), ((0x01, 0x01), (1, 1), 1))
        self.assertEqual((radio.band_pre['40M'], radio.band_att['15M']), (2, 0x12), 'each band its own setting back')
        self.assertTrue(res['bypassed'])
        self.assertFalse(radio.keyed)
        self.assertFalse(any(c[:2] == [0x1C, 0x00] and len(c) > 2 for c in radio.sent), 'never sets PTT')

    def test_waits_while_the_radio_transmits(self):
        radio = FakeRadio(ptt_for=3)
        res, _ = self.run_sweep(radio, [14_000_000, 14_010_000])
        self.assertEqual(len(res['points']), 2)

    def test_upload_keeps_trying_then_gives_up(self):
        t = time.time()
        self.assertIsNone(mac.upload({'x': 1}, 'http://127.0.0.1:9', keep_trying=0.5, every=0.2))
        self.assertLess(time.time() - t, 5)


if __name__ == '__main__':
    unittest.main()
