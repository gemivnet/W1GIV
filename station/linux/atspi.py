"""W1GIV station app, Linux: presses in WSJT-X through AT-SPI, the Linux accessibility bus, the way the Windows host
does through UI Automation. JSON lines on stdin and stdout, the same protocol as station/windows/host.ps1:
    {"id":1,"cmd":"uia.enableTx"}  ->  {"id":1,"ok":true,"result":"pressed"}
Commands: ping, uia.enableTx (press Enable Tx when it is off, until it is on), uia.haltTx (press Halt Tx until Enable Tx
and Tune are off), uia.hold {tick} (read Hold Tx Freq, press it when off
and tick is set), uia.txdf {hz} (set the Tx frequency box). WSJT-X must run with QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1
on the same session bus. Nothing here transmits by itself: the app presses Enable Tx only when the server asks.

Controls are found by role and label, not by position: the "Enable Tx" push button, the "Hold Tx Freq" check box and
the spin box whose text reads "Tx <n> Hz".
"""
import json
import re
import sys
import time

try:
    import pyatspi  # python3-pyatspi
except ImportError:  # the image always has it; a desktop without it gets a clear error on each call
    pyatspi = None


def app():
    if pyatspi is None:
        raise RuntimeError('python3-pyatspi is not installed')
    desk = pyatspi.Registry.getDesktop(0)
    for i in range(desk.childCount):
        a = desk.getChildAtIndex(i)
        if a is not None and (a.name or '').lower().replace('-', '').startswith('wsjtx'):
            return a
    raise RuntimeError('no WSJT-X on the accessibility bus')


def find(root, test, limit=20000):
    stack, seen = [root], 0
    while stack and seen < limit:
        n = stack.pop()
        seen += 1
        try:
            if test(n):
                return n
            stack.extend(n.getChildAtIndex(i) for i in range(n.childCount - 1, -1, -1))
        except Exception:  # a widget that went away mid-walk
            continue
    return None


def checked(n):
    return n.getState().contains(pyatspi.STATE_CHECKED)


def press(n):
    act = n.queryAction()
    for i in range(act.nActions):
        if act.getName(i).lower() in ('press', 'click', 'toggle'):
            return act.doAction(i)
    return act.doAction(0)


def control(label, roles):
    n = find(app(), lambda x: x.getRole() in roles and (x.name or '').replace('&', '').strip() == label)
    if n is None:
        raise RuntimeError(f'no "{label}" in WSJT-X')
    return n


# A press through AT-SPI is answered at once but done later by WSJT-X's GUI thread, and now and then not at all (seen in
# CI, 2026-12-16: Enable Tx on only at the third press; Halt Tx pressed and Enable Tx still on 10 s later). So every
# press that changes what goes out is read back and pressed again until it took: up to TRIES presses, WAIT s apart.
TRIES, WAIT = 4, 1.5


def until(test, seconds):
    end = time.monotonic() + seconds
    while True:
        if test():
            return True
        if time.monotonic() >= end:
            return False
        time.sleep(0.1)


def enable_tx_button():
    # a checkable QPushButton: Qt 5.15's bridge shows it as a check box with a Toggle action (which clicks it)
    return control('Enable Tx', (pyatspi.ROLE_CHECK_BOX, pyatspi.ROLE_TOGGLE_BUTTON, pyatspi.ROLE_PUSH_BUTTON))


def enable_tx():
    b = enable_tx_button()
    if checked(b):
        return 'already on'
    for n in range(1, TRIES + 1):
        if checked(b):  # on between two presses: the earlier press took late, pressing again would turn it off
            return 'pressed' if n == 2 else f'pressed {n - 1} times'
        press(b)
        if until(lambda: checked(b), WAIT):
            return 'pressed' if n == 1 else f'pressed {n} times'
    raise RuntimeError(f'Enable Tx still off after {TRIES} presses')


def tx_first(on):
    b = control('Tx even/1st', (pyatspi.ROLE_CHECK_BOX,))
    if checked(b) == on:
        return 'already so'
    for _ in range(TRIES):
        if checked(b) != on:  # an earlier press that took late must not be undone
            press(b)
        if until(lambda: checked(b) == on, WAIT / TRIES):
            return 'set'
    raise RuntimeError('Tx even/1st did not change')


def halt_tx():
    # WSJT-X's stopTxButton: Enable Tx off, Tune off, the CQ dropped. Done means Enable Tx and Tune are both off.
    halt = control('Halt Tx', (pyatspi.ROLE_PUSH_BUTTON,))
    watch = [enable_tx_button()]
    tune = find(app(), lambda x: x.getRole() in (pyatspi.ROLE_CHECK_BOX, pyatspi.ROLE_TOGGLE_BUTTON, pyatspi.ROLE_PUSH_BUTTON)
                and (x.name or '').replace('&', '').strip() == 'Tune')
    if tune is not None:
        watch.append(tune)
    for n in range(1, TRIES + 1):
        press(halt)  # pressing Halt again is always safe
        if until(lambda: not any(checked(w) for w in watch), WAIT):
            return 'pressed' if n == 1 else f'pressed {n} times'
    raise RuntimeError(f'Enable Tx or Tune still on after {TRIES} presses of Halt Tx')


def hold(tick):
    b = control('Hold Tx Freq', (pyatspi.ROLE_CHECK_BOX,))
    if tick and not checked(b):
        press(b)
    return checked(b)


TX_SPIN = re.compile(r'^Tx\s+\d+\s*Hz$')


def txdf(hz):
    if hz < 200 or hz > 3000:
        return 'out of range'
    a = app()
    n = find(a, lambda x: x.getRole() == pyatspi.ROLE_SPIN_BUTTON and TX_SPIN.match((x.queryText().getText(0, -1) if x.queryText() else '') or ''))
    if n is None:
        raise RuntimeError('no Tx frequency box in WSJT-X')
    n.queryValue().currentValue = float(hz)
    return 'set'


def run(cmd, args):
    if cmd == 'ping':
        return 'pong'
    if cmd == 'uia.enableTx':
        return enable_tx()
    if cmd == 'uia.txFirst':
        return tx_first(bool(args.get('on')))
    if cmd == 'uia.haltTx':
        return halt_tx()
    if cmd == 'uia.hold':
        return hold(bool(args.get('tick')))
    if cmd == 'uia.txdf':
        return txdf(int(args.get('hz', 0)))
    raise RuntimeError(f'unknown command {cmd}')


def main():
    for line in sys.stdin:
        if not line.strip():
            continue
        mid = None
        try:
            m = json.loads(line)
            mid = m.get('id')
            out = {'id': mid, 'ok': True, 'result': run(m.get('cmd'), m.get('args') or {})}
        except Exception as e:  # every failure goes back as an answer, the helper keeps running
            out = {'id': mid, 'ok': False, 'error': str(e)}
        sys.stdout.write(json.dumps(out) + '\n')
        sys.stdout.flush()


if __name__ == '__main__':
    main()
