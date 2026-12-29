#!/bin/sh
# CI's test of install-station.sh and the updater it installs: moving a station to the Rust app's image and back, the
# idle rule, and that the updater stays with the app the station has. Runs as root in a THROWAWAY container (it writes
# /opt, /etc and /var/lib), with docker, curl, systemctl and sleep replaced by stand-ins. Invented data only.
#   docker run --rm --network none -v "$PWD/station/linux:/s:ro" debian:trixie-slim sh /s/check-install.sh
set -eu
src=$(cd "$(dirname "$0")" && pwd)
[ -f /.dockerenv ] || { echo "only in a throwaway container"; exit 2; }
T=/tmp/check; BIN=$T/bin; mkdir -p "$BIN" /etc/systemd/system /usr/local/sbin
export T SRC="$src"
DIR=/opt/w1giv-station HOME_DIR=/var/lib/w1giv-station

cat > "$BIN/docker" <<'F'
#!/bin/sh
echo "docker $*" >> "$T/calls"
case "$*" in
  "compose ps -q station") [ -f "$T/stopped" ] || echo abc123 ;;
  "compose pull") [ ! -f "$T/nopull" ] || exit 1 ;;
  inspect*) echo "running 0" ;;
esac
F
cat > "$BIN/curl" <<'F'
#!/bin/sh
echo "curl $*" >> "$T/calls"
case "$*" in
  *station-compose.yaml) [ ! -f "$T/halfdl" ] || { echo 'serv' > "$3"; exit 18; }
    cp "${COMPOSE:-$SRC/station-compose.yaml}" "$3" ;;
  */api/station/agents) [ -f "$T/idle.json" ] || exit 22; cat "$T/idle.json" ;;
  *) exit 1 ;;
esac
F
printf '#!/bin/sh\nexit 0\n' > "$BIN/systemctl"; cp "$BIN/systemctl" "$BIN/sleep"; cp "$BIN/systemctl" "$BIN/chown"
chmod 755 "$BIN"/*
export PATH="$BIN:$PATH"

fail() { echo "FAIL: $1"; cat "$T/out" "$T/calls" "$DIR/.env" 2>/dev/null || true; exit 1; }
idle() { printf '{"agents":[],"idle":{"idle":%s,"lastTx":null,"reason":"x"},"server":{}}' "$1" > "$T/idle.json"; }
run() { : > "$T/calls"; code=0; sh "$src/install-station.sh" --server http://192.0.2.10:8080 "$@" > "$T/out" 2>&1 || code=$?; }
env_has() { grep -qx "$1" "$DIR/.env" || fail "$2: no $1 in .env"; }
image() { # what compose would pull, from .env and compose.yaml
  v=$(sed -n 's/^W1GIV_VERSION=//p' "$DIR/.env"); s=$(sed -n 's/^W1GIV_IMAGE_SUFFIX=//p' "$DIR/.env")
  sed -n 's/^ *image: //p' "$DIR/compose.yaml" | sed "s/\${W1GIV_VERSION[^}]*}/$v/; s/\${W1GIV_IMAGE_SUFFIX:-}/$s/"
}
is_image() { [ "$(image)" = "ghcr.io/gemivnet/w1giv-station:$1" ] || fail "$2: image $(image), not $1"; }

# a new station, then paired
run --code ABCD-EFGH --version 2.0.0; [ $code = 0 ] || fail "first install"
is_image 2.0.0 "first install"
echo '{"server":"http://192.0.2.10:8080","token":"invented-token"}' > "$HOME_DIR/pairing.json" # gitleaks:allow (invented)
echo keep > "$HOME_DIR/marker"

# busy, unreadable or unreachable: nothing changes
cp "$DIR/.env" "$T/env.was"
for state in false garbage gone; do
  case $state in false) idle false ;; garbage) echo '<html>sign in</html>' > "$T/idle.json" ;; gone) rm "$T/idle.json" ;; esac
  run --app rust --version 2.0.0; [ $code = 3 ] || fail "$state: exit $code, not 3"
  cmp -s "$DIR/.env" "$T/env.was" || fail "$state: .env changed"
  ! grep -Eq 'compose (up|pull|run)' "$T/calls" || fail "$state: the station was touched"
done

# idle: over to the Rust app, pairing kept, the container recreated
idle true
run --app rust --version 2.0.0; [ $code = 0 ] || fail "to rust"
is_image 2.0.0-rust "to rust"
grep -q 'compose up -d' "$T/calls" || fail "to rust: not started"
! grep -q 'compose run' "$T/calls" || fail "to rust: paired again without a code"
[ -f "$HOME_DIR/pairing.json" ] && [ -f "$HOME_DIR/marker" ] || fail "to rust: station folder lost"

# run again without --app: it stays
run --version 2.0.1; [ $code = 0 ] || fail "again"; is_image 2.0.1-rust "again"

# the updater the app asks: the version moves, the app does not
echo 2.0.2 > "$HOME_DIR/desired-version"
/usr/local/sbin/w1giv-station-update > "$T/out" 2>&1 || fail "updater"
is_image 2.0.2-rust "updater"

# no image to be had: everything as before
touch "$T/nopull"; cp "$DIR/.env" "$T/env.was"
run --app typescript --version 2.0.3; [ $code = 1 ] || fail "no image: exit $code"
cmp -s "$DIR/.env" "$T/env.was" || fail "no image: .env not put back"
rm "$T/nopull"

# a download that stops half way leaves the files as they were
touch "$T/halfdl"; cp "$DIR/compose.yaml" "$T/compose.was"
run --app typescript --version 2.0.3; [ $code != 0 ] || fail "half download: went on"
cmp -s "$DIR/compose.yaml" "$T/compose.was" || fail "half download: compose.yaml damaged"
[ ! -e "$DIR/compose.yaml.new" ] || fail "half download: temporary file left"
rm "$T/halfdl"

# a release from before the Rust app has none to move to
printf 'services:\n  station:\n    image: ghcr.io/gemivnet/w1giv-station:${W1GIV_VERSION:?}\n' > "$T/old-compose.yaml"
export COMPOSE="$T/old-compose.yaml"
run --app rust --version 1.0.0; [ $code = 2 ] || fail "old release: exit $code"
is_image 2.0.2-rust "old release"
unset COMPOSE

# and back
echo 2.0.2 > "$HOME_DIR/failed-version"
run --app typescript --version 2.0.3; [ $code = 0 ] || fail "back"
is_image 2.0.3 "back"
[ ! -f "$HOME_DIR/failed-version" ] || fail "back: failed-version kept"
[ -f "$HOME_DIR/pairing.json" ] || fail "back: pairing lost"

# a stopped station may be replaced without the server
touch "$T/stopped"; rm "$T/idle.json"
run --app rust --version 2.0.3; [ $code = 0 ] || fail "stopped station"; is_image 2.0.3-rust "stopped station"
echo "install-station.sh: moving to the Rust app and back ok"
