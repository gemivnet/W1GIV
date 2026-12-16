#!/bin/sh
# Starts what WSJT-X needs on a computer with no screen: a session bus with the accessibility bus (for the Enable Tx
# press), a virtual display, PulseAudio, then the station app, which starts WSJT-X and rigctld when the radio appears.
# W1GIV_VNC=1 also serves the virtual display over VNC on port 5900, with the password in W1GIV_VNC_PASSWORD.
set -eu
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/tmp/runtime-station}"
mkdir -p "$XDG_RUNTIME_DIR" && chmod 700 "$XDG_RUNTIME_DIR"
rm -f /tmp/.X99-lock
Xvfb :99 -screen 0 1600x1000x24 -nolisten tcp -noreset >/tmp/xvfb.log 2>&1 &
for i in $(seq 1 100); do xdpyinfo -display :99 >/dev/null 2>&1 && break; sleep 0.1; done
eval "$(dbus-launch --sh-syntax)"
export DBUS_SESSION_BUS_ADDRESS
# The accessibility bus, for the Enable Tx press. Qt 5.15 joins it reliably only when the bus address is on the X
# display (root window property AT_SPI_BUS) when WSJT-X starts: it then connects at once. Without it Qt connects
# later, and when its "enabled" event comes first it registers on a connection that is not there yet and never tries
# again. Xvfb runs with -noreset because without it the server resets whenever its last client disconnects, which
# wipes the property: WSJT-X then stayed off the bus in most starts (2026-12-16; 10 of 10 starts and 5 of 5 restarts
# joined after this). The address is set here too, so it does not depend on the launcher doing it.
/usr/libexec/at-spi-bus-launcher --launch-immediately >/tmp/at-spi.log 2>&1 &
a11y=""
for i in $(seq 1 100); do
  a11y=$(dbus-send --session --print-reply=literal --dest=org.a11y.Bus /org/a11y/bus org.a11y.Bus.GetAddress 2>/dev/null | tr -d ' ') && [ -n "$a11y" ] && break
  sleep 0.1
done
if [ -n "$a11y" ]; then xprop -display :99 -root -f AT_SPI_BUS 8s -set AT_SPI_BUS "$a11y"; else echo "the accessibility bus did not start: Enable Tx cannot be pressed" >&2; fi
pulseaudio --daemonize=no --exit-idle-time=-1 --disallow-exit -n -F /app/pulse.pa >/tmp/pulse.log 2>&1 &
for i in $(seq 1 50); do pactl info >/dev/null 2>&1 && break; sleep 0.1; done
if [ "${W1GIV_VNC:-0}" = "1" ]; then
  if [ -z "${W1GIV_VNC_PASSWORD:-}" ]; then echo "W1GIV_VNC=1 needs W1GIV_VNC_PASSWORD"; exit 2; fi
  x11vnc -display :99 -forever -shared -quiet -passwd "$W1GIV_VNC_PASSWORD" -rfbport 5900 >/tmp/vnc.log 2>&1 &
fi
case "${1:-run}" in
  run|pair|status|self-test|version) exec node /app/w1giv-station.cjs "$@" ;;
  *) exec "$@" ;;
esac
