#!/bin/sh
# Installs the W1GIV headless station on a Debian or Ubuntu computer beside the radio (amd64 or arm64):
# Docker if missing, the station container, and the host updater that moves it to the server's version when the
# station app asks (it does so only while the station is idle). Not yet proven on a radio.
#
# The installer and the updater run only an image whose digest is listed in the release's station-images.txt, which
# must match the release's SHA256SUMS, signed with the project's key. Check this script the same way before running
# it: https://w1giv.com/station/linux/
#
#   curl -fsSLO https://github.com/gemivnet/W1GIV/releases/download/vX.Y.Z/install-station.sh
#   sudo sh install-station.sh --server http://192.0.2.10:8080 --code ABCD-EFGH --version X.Y.Z
#
# The pairing code comes from the server's Setup page (Station computer). Run it again to repair or re-pair.
#
# --app rust moves the station to the image with the Rust station app (tag X.Y.Z-rust), --app typescript back. Without
# --app a station keeps the one it has (a new one gets typescript). Pairing and WSJT-X's settings stay. A station
# that is running is replaced only while the server says it is idle. Without --code the pairing is kept.
set -eu

SERVER="" CODE="" VERSION="" APP=""
while [ $# -gt 0 ]; do
  case "$1" in
    --server) SERVER="$2"; shift 2 ;;
    --code) CODE="$2"; shift 2 ;;
    --version) VERSION="$2"; shift 2 ;;
    --app) APP="$2"; shift 2 ;;
    *) echo "unknown option $1"; exit 2 ;;
  esac
done
[ "$(id -u)" = 0 ] || { echo "run it with sudo"; exit 2; }
[ -n "$SERVER" ] && [ -n "$VERSION" ] || { echo "usage: sudo sh install-station.sh --server URL --code CODE --version X.Y.Z [--app rust|typescript]"; exit 2; }
case "$APP" in ""|rust|typescript) ;; *) echo "--app is rust or typescript"; exit 2 ;; esac
echo "$VERSION" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || { echo "--version must look like 1.2.3"; exit 2; }

DIR=/opt/w1giv-station HOME_DIR=/var/lib/w1giv-station

if ! command -v docker >/dev/null 2>&1; then
  echo "Installing Docker from Docker's apt repository"
  apt-get update -q && apt-get install -yq ca-certificates curl
  . /etc/os-release
  install -m 0755 -d /etc/apt/keyrings
  curl -fsSL "https://download.docker.com/linux/$ID/gpg" -o /etc/apt/keyrings/docker.asc
  echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/docker.asc] https://download.docker.com/linux/$ID $VERSION_CODENAME stable" > /etc/apt/sources.list.d/docker.list
  apt-get update -q && apt-get install -yq docker-ce docker-ce-cli containerd.io docker-compose-plugin
fi
command -v openssl >/dev/null 2>&1 || { apt-get update -q && apt-get install -yq openssl; }

# A station that is running and paired is replaced only while the server says it is idle: nothing transmitting, Enable
# Tx off, nothing sent in the last 30 minutes (the rule the app's own update keeps). What cannot be read counts as busy.
if [ -f "$DIR/compose.yaml" ] && [ -f "$HOME_DIR/pairing.json" ]; then
  running=$(cd "$DIR" && docker compose ps -q station) || running=unknown
  if [ -n "$running" ]; then
    old=$(sed -n 's/^W1GIV_SERVER=//p' "$DIR/.env")
    if ! curl -fsS --max-time 15 "${old%/}/api/station/agents" 2>/dev/null | grep -q '"idle":{"idle":true'; then
      echo "The station is running and the server does not say it is idle (transmitting, Enable Tx on, a transmission"
      echo "in the last 30 minutes, or the server cannot be asked). Nothing was changed. Try again later, or stop the"
      echo "station first: cd $DIR && docker compose stop"
      exit 3
    fi
  fi
fi

tmp=$(mktemp -d)   # private (0700): nothing from the release is used before it is checked there
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' HUP INT TERM

# The one place that decides whether a release's files are the project's: the installer runs it now, the updater later.
cat > "$tmp/release" <<'VERIFY'
#!/bin/sh
# usage: w1giv-station-release VERSION DIR [FILE...]: downloads the release's signed checksums, station-images.txt and
# the FILEs into DIR, and succeeds only when the signature is the project's and every file matches its checksum.
set -eu
v=$1 d=$2
shift 2
for f in SHA256SUMS SHA256SUMS.sig station-images.txt "$@"; do
  curl -fsSL --max-time 60 -o "$d/$f" "https://github.com/gemivnet/W1GIV/releases/download/v$v/$f" ||
    { echo "could not download $f of version $v (no network, or the release does not have it)"; exit 1; }
done
# the public half of the release key (station/src/release-key.ts)
cat > "$d/release.pem" <<'KEY'
-----BEGIN PUBLIC KEY-----
MCowBQYDK2VwAyEAX0D1c6i98KBA4BaHXkT+t2XVK1b8tw5MdC1hAHPf+0M=
-----END PUBLIC KEY-----
KEY
openssl pkeyutl -help 2>&1 | grep -q rawin || { echo "checking the release signature needs OpenSSL 3 or newer"; exit 1; }
base64 -d "$d/SHA256SUMS.sig" > "$d/signature" 2>/dev/null &&
  openssl pkeyutl -verify -pubin -inkey "$d/release.pem" -rawin -in "$d/SHA256SUMS" -sigfile "$d/signature" >/dev/null 2>&1 ||
  { echo "BAD SIGNATURE: SHA256SUMS of version $v is not signed with the W1GIV release key. Do not use these files."; exit 1; }
for f in station-images.txt "$@"; do
  sum=$(sha256sum < "$d/$f")
  awk -v n="$f" -v s="${sum%% *}" '$2 == n && $1 == s { ok = 1 } END { exit !ok }' "$d/SHA256SUMS" ||
    { echo "$f of version $v does not match the signed SHA256SUMS. Do not use it."; exit 1; }
done
VERIFY

# the app this run installs: --app, else the one the station has
suffix=""
if [ -n "$APP" ]; then
  [ "$APP" != rust ] || suffix=-rust
elif [ -f "$DIR/.env" ]; then
  suffix=$(sed -n 's/^W1GIV_IMAGE_SUFFIX=//p' "$DIR/.env" | tail -n 1)
fi
sh "$tmp/release" "$VERSION" "$tmp" station-compose.yaml || { echo "nothing was changed"; exit 1; }
if [ "$suffix" = -rust ] && ! grep -q W1GIV_IMAGE_SUFFIX "$tmp/station-compose.yaml"; then
  echo "version $VERSION has no Rust station app: nothing was changed"
  exit 2
fi
digest=$(awk -v t="$VERSION$suffix" '$1 == t { print $2; exit }' "$tmp/station-images.txt")
if ! echo "$digest" | grep -Eqx 'sha256:[0-9a-f]{64}'; then
  [ "$suffix" != -rust ] || { echo "version $VERSION has no Rust station app: nothing was changed"; exit 2; }
  echo "station-images.txt lists no image for version $VERSION: nothing was changed"
  exit 1
fi
grep -q W1GIV_IMAGE_DIGEST "$tmp/station-compose.yaml" ||
  { echo "the compose file of version $VERSION cannot pin an image digest: nothing was changed"; exit 1; }

mkdir -p "$DIR" "$HOME_DIR"
chown 1001:1001 "$HOME_DIR"   # the container's station user
# what is there now, put back if the new images cannot be had
for f in compose.yaml .env; do [ ! -f "$DIR/$f" ] || cp -p "$DIR/$f" "$DIR/$f.before"; done
restore() { for f in compose.yaml .env; do [ ! -f "$DIR/$f.before" ] || mv "$DIR/$f.before" "$DIR/$f"; done; }
# copied beside the old one first: a copy that stops half way leaves the old file
cp "$tmp/station-compose.yaml" "$DIR/compose.yaml.new"
mv "$DIR/compose.yaml.new" "$DIR/compose.yaml"
[ -f "$DIR/.env" ] || printf 'W1GIV_VERSION=%s\nW1GIV_SERVER=%s\n' "$VERSION" "$SERVER" > "$DIR/.env"
sed -i -e '$a\' "$DIR/.env"   # a last line without its newline would swallow what is added
# the name the server lists this station under (inside the container the hostname is a container id)
grep -q '^W1GIV_STATION_NAME=' "$DIR/.env" || printf 'W1GIV_STATION_NAME=%s\n' "$(hostname)" >> "$DIR/.env"
sed -i "s/^W1GIV_VERSION=.*/W1GIV_VERSION=$VERSION/; s#^W1GIV_SERVER=.*#W1GIV_SERVER=$SERVER#; /^W1GIV_IMAGE_DIGEST=/d" "$DIR/.env"
printf 'W1GIV_IMAGE_DIGEST=@%s\n' "$digest" >> "$DIR/.env"
if [ -n "$APP" ]; then
  sed -i '/^W1GIV_IMAGE_SUFFIX=/d' "$DIR/.env"
  printf 'W1GIV_IMAGE_SUFFIX=%s\n' "$suffix" >> "$DIR/.env"
fi
chmod 600 "$DIR/.env"
install -m 0755 "$tmp/release" /usr/local/sbin/w1giv-station-release
# a version that failed with one app says nothing about the other
rm -f "$HOME_DIR/failed-version" "$HOME_DIR/desired-version"

# The updater: the station app writes the version it wants to $HOME_DIR/desired-version; this checks that release's
# signed image digest, pulls it and recreates the container. Nothing but a plain version number is accepted.
cat > /usr/local/sbin/w1giv-station-update <<'UPD'
#!/bin/sh
set -eu
DIR=/opt/w1giv-station
# a running station is replaced only while its server says it is idle; what cannot be read counts as busy
busy() {
  c=$(cd "$DIR" && docker compose ps -q station) || return 0
  [ -n "$c" ] || return 1
  old=$(sed -n 's/^W1GIV_SERVER=//p' "$DIR/.env")
  ! curl -fsS --max-time 15 "${old%/}/api/station/agents" 2>/dev/null | grep -q '"idle":{"idle":true'
}
want=$(head -c 32 /var/lib/w1giv-station/desired-version 2>/dev/null | tr -d '\r\n ')
echo "$want" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || { echo "ignoring desired-version '$want'"; exit 0; }
have=$(sed -n 's/^W1GIV_VERSION=//p' "$DIR/.env")
[ "$want" = "$have" ] && exit 0
# a version that failed here once is not tried again (the old app would otherwise ask for it at every idle moment)
if [ "$want" = "$(cat /var/lib/w1giv-station/failed-version 2>/dev/null)" ]; then echo "$want failed before: not tried again"; exit 0; fi
cd "$DIR"
# a compose.yaml without it would run whatever the tag points at
grep -q '^ *image:.*W1GIV_IMAGE_DIGEST' compose.yaml ||
  { echo "compose.yaml does not pin the image digest: $have keeps running. Run install-station.sh again."; exit 1; }
# nothing is changed unless the release's signed files name the image. A failure here is not held against the version.
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' HUP INT TERM
/usr/local/sbin/w1giv-station-release "$want" "$tmp" || { echo "$have keeps running"; exit 1; }
suffix=$(sed -n 's/^W1GIV_IMAGE_SUFFIX=//p' .env | tail -n 1)
digest=$(awk -v t="$want$suffix" '$1 == t { print $2; exit }' "$tmp/station-images.txt")
echo "$digest" | grep -Eqx 'sha256:[0-9a-f]{64}' ||
  { echo "station-images.txt lists no image $want$suffix: $have keeps running"; exit 1; }
had=$(sed -n 's/^W1GIV_IMAGE_DIGEST=//p' .env | tail -n 1)
# version and digest always change together
use() {
  sed -i -e "s/^W1GIV_VERSION=.*/W1GIV_VERSION=$1/; /^W1GIV_IMAGE_DIGEST=/d" -e '$a\' .env
  [ -z "$2" ] || printf 'W1GIV_IMAGE_DIGEST=%s\n' "$2" >> .env
}
echo "updating the station from $have to $want"
use "$want" "@$digest"
# up: the new container is running, and still running without a restart 30 s later
up() {
  sleep 30
  c=$(docker compose ps -q station) && [ -n "$c" ] &&
    [ "$(docker inspect -f '{{.State.Status}} {{.RestartCount}}' "$c")" = "running 0" ]
}
# a pull that fails (the network) says nothing about the version: it is asked for again later
if ! docker compose pull; then
  use "$have" "$had"
  echo "$want could not be pulled: it waits until the station app asks again"
  exit 1
fi
# a pull can take minutes: a transmission may have started since the station app asked
if busy; then
  use "$have" "$had"
  echo "the station is not idle any more: $want waits until it asks again"
  exit 0
fi
if docker compose up -d && up; then
  rm -f /var/lib/w1giv-station/desired-version
else
  echo "update to $want failed, back to $have"
  echo "$want" > /var/lib/w1giv-station/failed-version
  use "$have" "$had"
  docker compose up -d
  exit 1
fi
UPD
chmod 755 /usr/local/sbin/w1giv-station-update
cat > /etc/systemd/system/w1giv-station-update.service <<'UNIT'
[Unit]
Description=Move the W1GIV station to the version its app asked for
After=docker.service
[Service]
Type=oneshot
ExecStart=/usr/local/sbin/w1giv-station-update
UNIT
cat > /etc/systemd/system/w1giv-station-update.path <<'UNIT'
[Unit]
Description=Watch for a W1GIV station update request
[Path]
PathChanged=/var/lib/w1giv-station/desired-version
[Install]
WantedBy=multi-user.target
UNIT
# Before the computer sleeps, the radio goes back to receive: a transmitter keyed over CAT would stay on until the wake.
mkdir -p /usr/lib/systemd/system-sleep
cat > /usr/lib/systemd/system-sleep/w1giv-station <<'SLEEP'
#!/bin/bash
[ "$1" = pre ] || exit 0
# rigctld is published on W1GIV_RIGCTLD_BIND: an address of its own does not answer on 127.0.0.1
host=$(sed -n 's/^W1GIV_RIGCTLD_BIND=//p' /opt/w1giv-station/.env 2>/dev/null | tail -n 1 | tr -d '[]"'"'"' \r')
case "$host" in ""|0.0.0.0|::) host=127.0.0.1 ;; esac
timeout 4 bash -c 'exec 3<>/dev/tcp/"$1"/"$0" && printf "T 0\n" >&3 && read -r -t 3 -u 3 answer' "${W1GIV_RIGCTLD_PORT:-4532}" "$host" 2>/dev/null || true
SLEEP
chmod 755 /usr/lib/systemd/system-sleep/w1giv-station
systemctl daemon-reload
systemctl enable --now w1giv-station-update.path

cd "$DIR"
if ! docker compose pull; then
  restore
  echo "the station image for version $VERSION could not be pulled: nothing was changed"
  exit 1
fi
# asked again: the pull can take minutes, and a transmission may have started since
if [ -n "${running:-}" ] && ! curl -fsS --max-time 15 "${old%/}/api/station/agents" 2>/dev/null | grep -q '"idle":{"idle":true'; then
  restore
  echo "the station stopped being idle while the images were pulled: nothing was changed. Try again later."
  exit 3
fi
rm -f "$DIR/compose.yaml.before" "$DIR/.env.before"
if [ -n "$CODE" ]; then
  docker compose run --rm station pair --server "$SERVER" --code "$CODE"
  # the running app read its old pairing at start: a new container reads the new one
  docker compose up -d --force-recreate
else
  docker compose up -d
fi
echo "W1GIV station $VERSION is running. Its log: docker compose -f $DIR/compose.yaml logs -f"
