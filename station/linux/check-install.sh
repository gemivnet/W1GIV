#!/bin/sh
# CI's test of install-station.sh and the updater it installs: moving a station to the Rust app's image and back, the
# idle rule, that the updater stays with the app the station has, and that both run only an image whose digest a signed
# release lists. Runs as root in a THROWAWAY container (it writes /opt, /etc and /var/lib), with docker, curl,
# systemctl and sleep replaced by stand-ins (openssl too where there is none). Invented data only.
#   docker run --rm --network none -v "$PWD/station/linux:/s:ro" node:24-trixie-slim sh /s/check-install.sh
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
  inspect*) if [ -f "$T/crash" ]; then echo "restarting 3"; else echo "running 0"; fi ;;
esac
F
cat > "$BIN/curl" <<'F'
#!/bin/sh
echo "curl $*" >> "$T/calls"
url="" out=""
while [ $# -gt 0 ]; do
  case "$1" in -o) out=$2; shift ;; --max-time) shift ;; http*) url=$1 ;; esac
  shift
done
case "$url" in
  */releases/download/*)
    [ ! -f "$T/offline" ] || exit 6
    f=${url#*/releases/download/}
    case "$f" in */station-compose.yaml) [ ! -f "$T/halfdl" ] || { echo 'serv' > "$out"; exit 18; } ;; esac
    [ -f "$T/release/$f" ] || exit 22
    cp "$T/release/$f" "$out" ;;
  */api/station/agents) [ -f "$T/idle.json" ] || exit 22; cat "$T/idle.json" ;;
  *) exit 1 ;;
esac
F
printf '#!/bin/sh\nexit 0\n' > "$BIN/systemctl"; cp "$BIN/systemctl" "$BIN/sleep"; cp "$BIN/systemctl" "$BIN/chown"
chmod 755 "$BIN"/*
export PATH="$BIN:$PATH"

# a key made for this run. The pinned one is replaced in a COPY of the installer: the installer takes no key from
# outside.
node -e '
  const { generateKeyPairSync } = require("node:crypto"), fs = require("node:fs");
  for (const n of ["release", "other"]) {
    const k = generateKeyPairSync("ed25519");
    fs.writeFileSync(`${process.env.T}/${n}.key`, k.privateKey.export({ type: "pkcs8", format: "pem" }));
    fs.writeFileSync(`${process.env.T}/${n}.pub`, k.publicKey.export({ type: "spki", format: "der" }).toString("base64") + "\n");
  }'
sed "s#^MCowBQYDK2VwAyEA.*#$(cat "$T/release.pub")#" "$src/install-station.sh" > "$T/install-station.sh"
! cmp -s "$src/install-station.sh" "$T/install-station.sh" || { echo "FAIL: no pinned key to replace"; exit 1; }
# where there is no openssl (the node image), node does the one thing the installer asks of it
if ! command -v openssl >/dev/null 2>&1; then
  echo "no openssl here: standing in for it with node's crypto"
  cat > "$BIN/openssl" <<'F'
#!/usr/bin/env node
const a = process.argv.slice(2), fs = require('node:fs'), of = (n) => fs.readFileSync(a[a.indexOf(n) + 1]);
if (a.includes('-help')) { console.log(' -rawin'); process.exit(0); }
if (a[0] !== 'pkeyutl' || !['-verify', '-pubin', '-rawin'].every((o) => a.includes(o))) process.exit(2);
process.exit(require('node:crypto').verify(null, of('-in'), of('-inkey'), of('-sigfile')) ? 0 : 1);
F
  chmod 755 "$BIN/openssl"
fi

sha() { printf %s "$1" | sha256sum | cut -d' ' -f1; }
sign() { # version, key name
  node -e 'const fs = require("node:fs"); const [f, k] = process.argv.slice(1);
    fs.writeFileSync(f + ".sig", require("node:crypto").sign(null, fs.readFileSync(f), fs.readFileSync(k)).toString("base64") + "\n")' \
    "$T/release/v$1/SHA256SUMS" "$T/$2.key"
}
release() { # version [compose file]: a signed release as the workflow lays it out
  r="$T/release/v$1"; rm -rf "$r"; mkdir -p "$r"
  cp "${2:-$src/station-compose.yaml}" "$r/station-compose.yaml"
  printf '%s sha256:%s\n' "$1" "$(sha "$1")" "$1-rust" "$(sha "$1-rust")" > "$r/station-images.txt"
  (cd "$r" && sha256sum -- station-compose.yaml station-images.txt > SHA256SUMS)
  sign "$1" release
}
for v in 2.0.0 2.0.1 2.0.2 2.0.3 2.0.4; do release $v; done

fail() { echo "FAIL: $1"; cat "$T/out" "$T/calls" "$DIR/.env" 2>/dev/null || true; exit 1; }
idle() { printf '{"agents":[],"idle":{"idle":%s,"lastTx":null,"reason":"x"},"server":{}}' "$1" > "$T/idle.json"; }
run() { : > "$T/calls"; code=0; sh "$T/install-station.sh" --server http://192.0.2.10:8080 "$@" > "$T/out" 2>&1 || code=$?; }
env_has() { grep -qx "$1" "$DIR/.env" || fail "$2: no $1 in .env"; }
image() { # what compose would pull, from .env and compose.yaml
  v=$(sed -n 's/^W1GIV_VERSION=//p' "$DIR/.env"); s=$(sed -n 's/^W1GIV_IMAGE_SUFFIX=//p' "$DIR/.env")
  d=$(sed -n 's/^W1GIV_IMAGE_DIGEST=//p' "$DIR/.env")
  sed -n 's/^ *image: //p' "$DIR/compose.yaml" |
    sed "s/\${W1GIV_VERSION[^}]*}/$v/; s/\${W1GIV_IMAGE_SUFFIX:-}/$s/; s/\${W1GIV_IMAGE_DIGEST:-}/$d/"
}
is_image() {
  [ "$(image)" = "ghcr.io/gemivnet/w1giv-station:$1@sha256:$(sha "$1")" ] || fail "$2: image $(image), not $1 and its digest"
}
update() { : > "$T/calls"; code=0; /usr/local/sbin/w1giv-station-update > "$T/out" 2>&1 || code=$?; }
# the ways a release can fail its check. Each leaves a version 2.0.4 the installer and updater must not touch.
spoil() {
  release 2.0.4; r="$T/release/v2.0.4"
  case $1 in
    signature) sign 2.0.4 other ;;
    images) printf '2.0.4 sha256:%s\n2.0.4-rust sha256:%s\n' "$(sha evil)" "$(sha evil)" > "$r/station-images.txt" ;;
    sums) echo "$(sha evil)  extra" >> "$r/SHA256SUMS" ;;
    nosig) rm "$r/SHA256SUMS.sig" ;;
    nolist) rm "$r/station-images.txt" ;;
    otherversion) cp "$T"/release/v2.0.3/station-images.txt "$T"/release/v2.0.3/SHA256SUMS* "$r/" ;;
    offline) touch "$T/offline" ;;
  esac
}
says() {
  case $1 in
    signature|sums) echo "BAD SIGNATURE" ;;
    images) echo "station-images.txt of version 2.0.4 does not match" ;;
    nosig|nolist|offline) echo "could not download" ;;
    otherversion) echo "lists no image\|has no Rust station app" ;;
  esac
}
BAD="signature images sums nosig nolist otherversion offline"

# nothing is installed on a computer whose release does not check out
idle true
for how in $BAD; do
  spoil $how
  run --code ABCD-EFGH --version 2.0.4; [ $code != 0 ] || fail "new station, $how: went on"
  grep -q "$(says $how)" "$T/out" || fail "new station, $how: does not say why"
  [ ! -e "$DIR/.env" ] && [ ! -e /usr/local/sbin/w1giv-station-update ] || fail "new station, $how: something was written"
  rm -f "$T/offline"
done
rm "$T/idle.json"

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

# the updater the app asks: the version and its digest move, the app does not
echo 2.0.2 > "$HOME_DIR/desired-version"
update; [ $code = 0 ] || fail "updater"
is_image 2.0.2-rust "updater"

# a release that does not check out: the running version stays, nothing is pulled, the version is not marked failed
cp "$DIR/.env" "$T/env.was"; cp "$DIR/compose.yaml" "$T/compose.was"
for how in $BAD; do
  spoil $how
  echo 2.0.4 > "$HOME_DIR/desired-version"
  update; [ $code = 1 ] || fail "updater, $how: exit $code"
  grep -q "$(says $how)" "$T/out" || fail "updater, $how: does not say why"
  cmp -s "$DIR/.env" "$T/env.was" || fail "updater, $how: .env changed"
  ! grep -Eq 'compose (up|pull)' "$T/calls" || fail "updater, $how: the station was touched"
  [ ! -e "$HOME_DIR/failed-version" ] || fail "updater, $how: marked as failed"
  run --version 2.0.4; [ $code != 0 ] || fail "installer, $how: went on"
  grep -q "$(says $how)" "$T/out" || fail "installer, $how: does not say why"
  cmp -s "$DIR/.env" "$T/env.was" && cmp -s "$DIR/compose.yaml" "$T/compose.was" || fail "installer, $how: files changed"
  ! grep -Eq 'compose (up|pull)' "$T/calls" || fail "installer, $how: the station was touched"
  rm -f "$T/offline"
done
release 2.0.4; echo '# altered' >> "$T/release/v2.0.4/station-compose.yaml"
run --version 2.0.4; [ $code = 1 ] || fail "altered compose: exit $code"
grep -q 'station-compose.yaml of version 2.0.4 does not match' "$T/out" || fail "altered compose: does not say why"
cmp -s "$DIR/compose.yaml" "$T/compose.was" || fail "altered compose: used"

# a new version that does not stay up: the old version and the old digest come back
release 2.0.4; touch "$T/crash"; echo 2.0.4 > "$HOME_DIR/desired-version"
update; [ $code = 1 ] || fail "rollback: exit $code"
is_image 2.0.2-rust "rollback"
[ "$(cat "$HOME_DIR/failed-version")" = 2.0.4 ] || fail "rollback: not marked as failed"
rm "$T/crash" "$HOME_DIR/failed-version" "$HOME_DIR/desired-version"

# no image to be pulled, or no longer idle after the pull: the old digest stays too
touch "$T/nopull"; echo 2.0.4 > "$HOME_DIR/desired-version"
update; [ $code = 1 ] || fail "updater, no pull: exit $code"
is_image 2.0.2-rust "updater, no pull"
rm "$T/nopull"; idle false
update; [ $code = 0 ] || fail "updater, busy: exit $code"
is_image 2.0.2-rust "updater, busy"
idle true; rm "$HOME_DIR/desired-version"

# a compose.yaml that would ignore the digest is not updated
cp "$DIR/compose.yaml" "$T/compose.was"; sed -i 's/${W1GIV_IMAGE_DIGEST:-}$//' "$DIR/compose.yaml"
echo 2.0.4 > "$HOME_DIR/desired-version"
update; [ $code = 1 ] || fail "unpinned compose: exit $code"
env_has 'W1GIV_VERSION=2.0.2' "unpinned compose"
cp "$T/compose.was" "$DIR/compose.yaml"; rm "$HOME_DIR/desired-version"

# before a sleep the radio is put on receive, also when rigctld is published on one address only
echo 'W1GIV_RIGCTLD_BIND=127.0.0.2' >> "$DIR/.env"
node -e 'require("node:net").createServer((c) => c.on("data", (d) => {
  require("node:fs").appendFileSync(process.env.T + "/rig", d); c.end("RPRT 0\n"); process.exit(0); }))
  .listen(4532, "127.0.0.2", () => require("node:fs").writeFileSync(process.env.T + "/listening", ""));
  setTimeout(() => process.exit(1), 10000)' &
rig=$!
i=0; while [ ! -e "$T/listening" ] && [ $i -lt 100 ]; do i=$((i + 1)); /bin/sleep 0.1; done
/usr/lib/systemd/system-sleep/w1giv-station pre
wait $rig || fail "sleep hook: rigctld on 127.0.0.2 was not reached"
grep -qx 'T 0' "$T/rig" || fail "sleep hook: no unkey"
sed -i '/^W1GIV_RIGCTLD_BIND=/d' "$DIR/.env"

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
release 1.0.0 "$T/old-compose.yaml"
run --app rust --version 1.0.0; [ $code = 2 ] || fail "old release: exit $code"
is_image 2.0.2-rust "old release"

# and back
echo 2.0.2 > "$HOME_DIR/failed-version"
run --app typescript --version 2.0.3; [ $code = 0 ] || fail "back"
is_image 2.0.3 "back"
[ ! -f "$HOME_DIR/failed-version" ] || fail "back: failed-version kept"
[ -f "$HOME_DIR/pairing.json" ] || fail "back: pairing lost"

# a stopped station may be replaced without the server
touch "$T/stopped"; rm "$T/idle.json"
run --app rust --version 2.0.3; [ $code = 0 ] || fail "stopped station"; is_image 2.0.3-rust "stopped station"
echo "install-station.sh: moving to the Rust app and back, the signed digests ok"
