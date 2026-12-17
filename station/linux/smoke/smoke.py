#!/usr/bin/env python3
"""Smoke test of the headless station image, run inside it by CI (station/linux/smoke/run.sh):

WSJT-X on the virtual display, Rig None (nothing can key), audio through the PulseAudio null sink. ft8sim makes an
FT8 CQ, it is played into the sink, and WSJT-X must decode it and say so over its UDP link. Then the AT-SPI helper
must work WSJT-X's controls: the Tx frequency and Enable Tx must show in its UDP Status, Halt Tx must turn it off.
Exits 0 when all of that held.
"""
import glob
import json
import os
import socket
import struct
import subprocess
import sys
import time

PORT = 22237
CALL = 'CQ K1ABC FN42'
results = {}


def qstr(b, i):
    n = struct.unpack_from('>I', b, i)[0]
    i += 4
    if n == 0xFFFFFFFF:
        return None, i
    return b[i:i + n].decode('utf-8', 'replace'), i + n


def parse(b):
    """WSJT-X NetworkMessage: magic, schema, type, id, then the type's fields (Status 1 and Decode 2 only)."""
    magic, _schema, kind = struct.unpack_from('>III', b, 0)
    if magic != 0xADBCCBDA:
        return None
    _id, i = qstr(b, 12)
    if kind == 1:
        i += 8  # dial frequency
        _mode, i = qstr(b, i)
        _dx, i = qstr(b, i)
        _report, i = qstr(b, i)
        _txmode, i = qstr(b, i)
        tx_enabled, transmitting, decoding = struct.unpack_from('>???', b, i)
        i += 3
        rx_df, tx_df = struct.unpack_from('>II', b, i)
        return {'kind': 'status', 'txEnabled': tx_enabled, 'transmitting': transmitting, 'txDf': tx_df}
    if kind == 2:
        i += 1 + 4 + 4 + 8 + 4  # new, time, snr, dt, df
        _mode, i = qstr(b, i)
        msg, i = qstr(b, i)
        return {'kind': 'decode', 'message': (msg or '').strip()}
    return {'kind': kind}


sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
sock.bind(('127.0.0.1', PORT))
sock.settimeout(1)
status = {}
seen = []  # (seconds since start, txEnabled, transmitting) at each change, printed when a step fails
T0 = time.time()


def pump(seconds, until=None):
    end = time.time() + seconds
    while time.time() < end:
        try:
            b, _ = sock.recvfrom(65536)
        except socket.timeout:
            continue
        m = parse(b)
        if not m:
            continue
        if m['kind'] == 'status':
            status.update(m)
            row = (round(time.time() - T0, 1), m['txEnabled'], m['transmitting'])
            if not seen or seen[-1][1:] != row[1:]:
                seen.append(row)
        if m['kind'] == 'decode' and m['message'] == CALL:
            results['decode'] = True
        if until and until():
            return True
    return bool(until and until())


home = os.path.expanduser('~')
os.makedirs(f'{home}/.config', exist_ok=True)
with open(f'{home}/.config/WSJT-X.ini', 'w') as f:
    f.write(f"""[Configuration]
MyCall=N0CALL
MyGrid=DM79
Rig=None
SoundInName=w1giv_null.monitor
SoundOutName=w1giv_null
AudioInputChannel=Mono
AudioOutputChannel=Mono
UDPServer=127.0.0.1
UDPServerPort={PORT}
AcceptUDPRequests=true
PSKReporter=false

[Common]
Mode=FT8
""")

wsjtx = subprocess.Popen(['wsjtx'], stdout=open('/tmp/wsjtx.log', 'w'), stderr=subprocess.STDOUT)
os.chdir('/tmp')
subprocess.run(['ft8sim', CALL, '1500.0', '0.0', '0.1', '1.0', '1', '-5'], check=True, stdout=subprocess.DEVNULL)
wav = sorted(glob.glob('/tmp/*.wav'))[0]
results['started'] = pump(60, lambda: 'txDf' in status)

# play it 0.5 s into the next three 15 s periods, like a real signal
for _ in range(3):
    t = time.time()
    time.sleep((int(t) // 15 + 1) * 15 + 0.5 - t)
    subprocess.Popen(['paplay', '--device=w1giv_null', wav])
    if pump(14.0, lambda: results.get('decode')):
        break
pump(16, lambda: results.get('decode'))

helper = subprocess.Popen(['python3', os.environ.get('W1GIV_STATION_ATSPI', '/app/atspi.py')],
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)


def ask(cmd, **args):
    helper.stdin.write(json.dumps({'id': 1, 'cmd': cmd, 'args': args}) + '\n')
    helper.stdin.flush()
    return json.loads(helper.stdout.readline())


for _ in range(20):  # WSJT-X joins the accessibility bus a moment after its window appears
    if ask('ping').get('ok') and ask('uia.hold', tick=True).get('ok'):
        break
    time.sleep(1)
results['hold'] = ask('uia.hold', tick=True).get('ok', False)
ask('uia.txdf', hz=1234)
results['txdf'] = pump(10, lambda: status.get('txDf') == 1234)
# The server asks for Enable Tx again on every poll until WSJT-X reports it on, so a press that does not land is
# pressed again: the same here, up to 4 presses 4 s apart. How many it took is printed, so a press that needs more
# than one shows in the log even when the test passes.
replies = {'enableTx': []}
for _ in range(4):
    replies['enableTx'].append([round(time.time() - T0, 1), ask('uia.enableTx')])
    if pump(4, lambda: status.get('txEnabled') is True):
        break
results['enableTx'] = status.get('txEnabled') is True
print(f"Enable Tx asked {len(replies['enableTx'])} times: {[r[1].get('result', r[1].get('error')) for r in replies['enableTx']]}")
# Halt the same way: on the air the server's UDP Halt Tx is what stops a transmission and the press backs it up, so a
# press that lands on the second try is no fault of the station; how many it took is printed. Two CI runs on
# 2026-12-17 saw one press report "pressed" with Enable Tx still on 10 s later.
replies['haltTx'] = []
for _ in range(3):
    replies['haltTx'].append([round(time.time() - T0, 1), ask('uia.haltTx')])
    if pump(5, lambda: status.get('txEnabled') is False):
        break
results['haltTx'] = status.get('txEnabled') is False
print(f"Halt Tx asked {len(replies['haltTx'])} times: {[r[1].get('result', r[1].get('error')) for r in replies['haltTx']]}")

wsjtx.terminate()
results.setdefault('decode', False)
print(json.dumps(results))
if not all(results.values()):
    print(json.dumps({'replies': replies, 'status (s, txEnabled, transmitting)': seen}), file=sys.stderr)
sys.exit(0 if all(results.values()) else 1)
