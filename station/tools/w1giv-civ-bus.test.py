"""Tests for w1giv-civ-bus.py on a simulated CI-V bus (no radio, no serial port).

    python3 -I station/tools/w1giv-civ-bus.test.py

The fake bus behaves like a CT-17's one wire: every frame written comes back as an echo, then the radio whose address
it names answers (FB, FA or data). Radios with invented state; nothing here is anyone's real setup.
"""
import importlib.util, os, socket, sys, threading, time, unittest
sys.dont_write_bytecode = True  # no __pycache__ beside the helper

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location('civbus', os.path.join(HERE, 'w1giv-civ-bus.py'))
civ = importlib.util.module_from_spec(spec); spec.loader.exec_module(civ)
civ.log = lambda *a: None


class FakeRadio:
    def __init__(self, address, freq_bytes=5, smeter=None, memories=99, vfo_cmd=(0x07,)):
        self.address, self.freq_bytes, self.smeter = address, freq_bytes, smeter
        self.freq, self.mode, self.mem, self.memories, self.vfo_cmd = 145_000_000, 0x05, None, {}, vfo_cmd
        self.max_mem = memories
        self.seen = []

    def answer(self, body):
        self.seen.append(bytes(body))
        c, d = body[0], body[1:]
        if c == 0x03 and not d: return bytes([0x03]) + civ.to_bcd_le(self.freq, self.freq_bytes)
        if c == 0x05:
            self.freq = civ.from_bcd_le(d); return b'\xfb'
        if c == 0x04 and not d: return bytes([0x04, self.mode, 0x01])
        if c == 0x06:
            self.mode = d[0]; return b'\xfb'
        if c == 0x07: return b'\xfb' if tuple(body) == self.vfo_cmd else b'\xfa'
        if c == 0x08:
            ch = civ.from_bcd_be(d)
            if ch > self.max_mem: return b'\xfa'
            self.mem = ch; return b'\xfb'
        if c == 0x09:
            self.memories[self.mem] = (self.freq, self.mode); return b'\xfb'
        if c == 0x0A:
            if self.mem not in self.memories: return b'\xfa'
            self.freq, self.mode = self.memories[self.mem]; return b'\xfb'
        if c == 0x15 and d == b'\x02' and self.smeter is not None: return bytes([0x15, 0x02]) + civ.to_bcd_be(self.smeter, 2)
        return b'\xfa'


class FakeBus:
    """A serial-port stand-in: write() puts the echo and the addressed radio's answer in the read buffer."""

    def __init__(self, radios, collide_first=0, chatter=False):
        self.radios = {r.address: r for r in radios}
        self.out = bytearray(); self.writes = []
        self.collide_first, self.chatter = collide_first, chatter
        self.lock = threading.Lock(); self.closed = False

    def write(self, frame):
        with self.lock:
            self.writes.append(bytes(frame))
            if self.collide_first:
                self.collide_first -= 1
                self.out += frame[:5] + b'\xfc\xfc\xfc\xfd'; return len(frame)
            self.out += frame  # the one-wire echo
            if self.chatter:  # another radio announcing a frequency change (transceive) at the same time
                self.out += b'\xfe\xfe\x00\x14\x00' + civ.to_bcd_le(432_100_000, 5) + b'\xfd'
            to, body = frame[2], frame[4:-1]
            r = self.radios.get(to)
            if r is not None:
                self.out += bytes([0xFE, 0xFE, 0xE0, to]) + r.answer(body) + b'\xfd'
            return len(frame)

    def read(self, n):
        with self.lock:
            chunk = bytes(self.out[:n]); del self.out[:n]
        if not chunk: time.sleep(0.005)
        return chunk

    def reset_input_buffer(self):
        with self.lock: self.out.clear()

    def close(self): self.closed = True


def make(radios, **kw):
    bus = FakeBus(radios, **kw)
    return bus, civ.Bus(lambda: bus, timeout=0.3)


class Bcd(unittest.TestCase):
    def test_round_trip(self):
        self.assertEqual(civ.to_bcd_le(14_074_000, 5), bytes([0x00, 0x40, 0x07, 0x14, 0x00]))
        self.assertEqual(civ.from_bcd_le(bytes([0x00, 0x40, 0x07, 0x14, 0x00])), 14_074_000)
        self.assertEqual(civ.to_bcd_le(1_296_100_000, 5), bytes([0x00, 0x00, 0x10, 0x96, 0x12]))
        self.assertEqual(civ.to_bcd_be(123, 2), bytes([0x01, 0x23]))
        with self.assertRaises(ValueError): civ.to_bcd_le(1_296_100_000, 4)
        with self.assertRaises(ValueError): civ.from_bcd_le(b'\x1a')

    def test_smeter_scale(self):
        self.assertEqual(civ.smeter_db(0), -54)
        self.assertEqual(civ.smeter_db(120), 0)
        self.assertEqual(civ.smeter_db(241), 60)


class Radios(unittest.TestCase):
    def test_each_radio_answers_only_its_address(self):
        a, b = FakeRadio(0x34, smeter=150), FakeRadio(0x10)
        b.freq = 144_200_000
        _, bus = make([a, b])
        r7100, r275 = civ.Radio(bus, 'IC-R7100'), civ.Radio(bus, 'IC-275')
        self.assertEqual(r7100.get_freq(), 145_000_000)
        self.assertEqual(r275.get_freq(), 144_200_000)
        r7100.set_freq(1_296_100_000)
        self.assertEqual(a.freq, 1_296_100_000)
        self.assertEqual(b.freq, 144_200_000)

    def test_ic735_uses_four_byte_frequencies(self):
        r = FakeRadio(0x04, freq_bytes=4); r.freq = 7_074_000
        fb, bus = make([r])
        x = civ.Radio(bus, 'IC-735')
        self.assertEqual(x.get_freq(), 7_074_000)
        x.set_freq(14_074_000)
        self.assertEqual(fb.writes[-1], bytes([0xFE, 0xFE, 0x04, 0xE0, 0x05, 0x00, 0x40, 0x07, 0x14, 0xFD]))

    def test_no_answer_is_a_timeout_not_a_hang(self):
        _, bus = make([])
        t = time.monotonic()
        with self.assertRaises(civ.CivError) as e: civ.Radio(bus, 'IC-475').get_freq()
        self.assertEqual(e.exception.code, -5)
        self.assertLess(time.monotonic() - t, 2.0)

    def test_collision_is_sent_again(self):
        fb, bus = make([FakeRadio(0x34)], collide_first=1)
        self.assertEqual(civ.Radio(bus, 'IC-R7100').get_freq(), 145_000_000)
        self.assertEqual(len(fb.writes), 2)

    def test_other_radios_chatter_is_ignored(self):
        _, bus = make([FakeRadio(0x34)], chatter=True)
        self.assertEqual(civ.Radio(bus, 'IC-R7100').get_freq(), 145_000_000)

    def test_refusal_is_rprt_9(self):
        _, bus = make([FakeRadio(0x34, memories=99)])
        out = civ.handle_line(civ.Radio(bus, 'IC-R7100'), '+E 500')
        self.assertTrue(out.endswith('RPRT -9\n'), out)

    def test_vfo_falls_back_to_07_00(self):
        r = FakeRadio(0x34, vfo_cmd=(0x07, 0x00))
        _, bus = make([r])
        self.assertTrue(civ.handle_line(civ.Radio(bus, 'IC-R7100'), '+V VFOA').endswith('RPRT 0\n'))
        self.assertEqual(r.seen[-1], b'\x07\x00')


class Rigctld(unittest.TestCase):
    """The replies W1GIV's client parses (src/features/rigs/rigctld.ts)."""

    def setUp(self):
        self.r = FakeRadio(0x34, smeter=120)
        _, bus = make([self.r, FakeRadio(0x10)])
        self.radio = civ.Radio(bus, 'IC-R7100')

    def test_extended_replies(self):
        h = lambda l: civ.handle_line(self.radio, l)
        self.assertEqual(h('+f'), 'get_freq:\nFrequency: 145000000\nRPRT 0\n')
        self.assertEqual(h('+F 162550000'), 'set_freq: 162550000\nRPRT 0\n')
        self.assertEqual(self.r.freq, 162_550_000)
        self.assertEqual(h('+M AM 0'), 'set_mode: AM 0\nRPRT 0\n')
        self.assertEqual(h('+m'), 'get_mode:\nMode: AM\nPassband: 0\nRPRT 0\n')
        self.assertEqual(h('+l STRENGTH'), 'get_level: STRENGTH\n0\nRPRT 0\n')
        self.assertEqual(h('+t'), 'get_ptt:\nPTT: 0\nRPRT 0\n')
        self.assertEqual(h('+l RFPOWER'), 'l:\nRPRT -11\n')
        self.assertEqual(h('+M DIGI 0'), 'M:\nRPRT -1\n')

    def test_nothing_can_key(self):
        for line in ('+T 1', '+\\set_ptt 1', '+T 0', '+\\send_morse CQ'):
            self.assertTrue(civ.handle_line(self.radio, line).endswith('RPRT -11\n'), line)

    def test_no_smeter_is_rprt_11(self):
        _, bus = make([FakeRadio(0x10)])
        self.assertTrue(civ.handle_line(civ.Radio(bus, 'IC-275'), '+l STRENGTH').endswith('RPRT -11\n'))

    def test_memory_write_and_recall(self):
        h = lambda l: civ.handle_line(self.radio, l)
        for line in ('+V VFOA', '+F 146520000', '+M FM 0', '+E 12', '+G FROM_VFO', '+F 100000000', '+G TO_VFO'):
            self.assertTrue(h(line).endswith('RPRT 0\n'), line)
        self.assertEqual(self.r.memories[12], (146_520_000, 0x05))
        self.assertEqual(h('+f'), 'get_freq:\nFrequency: 146520000\nRPRT 0\n')

    def test_over_tcp(self):
        srv = civ.serve(self.radio, '127.0.0.1', 0)
        port = srv.server_address[1]
        try:
            s = socket.create_connection(('127.0.0.1', port), timeout=3)
            s.sendall(b'+f\n+l STRENGTH\n')
            got = b''
            while got.count(b'RPRT') < 2: got += s.recv(1024)
            self.assertEqual(got.decode(), 'get_freq:\nFrequency: 145000000\nRPRT 0\nget_level: STRENGTH\n0\nRPRT 0\n')
            s.close()
        finally:
            srv.shutdown(); srv.server_close()

    def test_adapter_unplugged_then_back(self):
        state = {'up': False}
        fb = FakeBus([self.r])

        def opener():
            if not state['up']: raise OSError('could not open port COM9')
            return fb
        bus = civ.Bus(opener, timeout=0.2, retries=0)
        radio = civ.Radio(bus, 'IC-R7100')
        self.assertTrue(civ.handle_line(radio, '+f').endswith('RPRT -5\n'))
        state['up'] = True
        self.assertEqual(civ.handle_line(radio, '+f'), 'get_freq:\nFrequency: 145000000\nRPRT 0\n')


if __name__ == '__main__':
    unittest.main(verbosity=1)
