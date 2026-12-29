#!/bin/sh
# Starts the server image all three ways and tries what a release must not break: healthz, version, the pages, a contact
# written to the log, a clean stop on SIGTERM, Restart, and (the Rust way) either program killed. Then the data the Rust
# server alone wrote, settings and stations changed included, is opened by the two other ways.
#   scripts/image-smoke.sh <image> [name prefix]
# The containers are on a network with no way out, so nothing they run reaches an outside service; only this machine
# reaches them, at their own address. Everything made here is removed again. Invented data only.
set -eu
image=$1
p=${2:-w1giv-smoke}
net="$p-net"
here=$(cd "$(dirname "$0")/.." && pwd)

cleanup() {
  for c in "$p-back-typescript" "$p-back-rust" "$p-back-rust-only" "$p-ts" "$p-rust" "$p-alone"; do
    docker rm -f "$c" >/dev/null 2>&1 || true
    docker volume rm "$c" >/dev/null 2>&1 || true
  done
  docker network rm "$net" >/dev/null 2>&1 || true
}
trap cleanup EXIT
cleanup
docker network create --internal "$net" >/dev/null

fail() {
  echo "smoke: $*" >&2
  docker logs --tail 60 "$c" >&2 || true
  exit 1
}

url() { echo "http://$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$c"):8080"; }
get() { curl -sSf --max-time 10 "$(url)$1"; }
post() { curl -sSf --max-time 10 -H 'X-W1GIV: 1' -H 'Content-Type: application/json' -d "$2" "$(url)$1"; }
healthy() {
  i=0
  until curl -sf --max-time 5 "$(url)/healthz" >/dev/null 2>&1; do
    i=$((i + 1))
    [ "$i" -lt 120 ] || fail "not healthy after 60 s"
    sleep 0.5
  done
}
restarts() { docker inspect -f '{{.RestartCount}}' "$c"; }
# wait until docker has started the container again, after the count given
restarted() {
  i=0
  until [ "$(restarts)" -gt "$1" ]; do
    i=$((i + 1))
    [ "$i" -lt 120 ] || fail "not started again after 60 s"
    sleep 0.5
  done
  healthy
}
logged() { get '/api/qsos?call=K1ABC' | grep -q '"K1ABC"' || fail "the contact is not in the log"; }
# the process ids inside whose command line holds the text (the first process is 1)
pid_of() {
  # the text goes in by the environment, so that the search does not find itself
  docker exec -e P="$1" "$c" sh -c 'for d in /proc/[0-9]*; do case "$(tr "\0" " " < $d/cmdline 2>/dev/null)" in *"$P"*) [ ${d#/proc/} = 1 ] || { echo ${d#/proc/}; break; } ;; esac; done'
}

# run a way on the data of another: a new container on the same volume
on_volume() {
  c="$p-back-$1"
  volume=$2
  set -- --name "$c" --network "$net" --memory 1g --memory-swap 1g -v "$volume:/data" \
    -e W1GIV_LOTW_USERS=off -e W1GIV_CALLOOK=off -e W1GIV_CTY_URL=off -e W1GIV_SERVER="$1"
  docker run -d "$@" "$image" >/dev/null
  healthy
}

for way in ts rust alone; do
  c="$p-$way"
  echo "smoke: the $way way"
  set -- --name "$c" --network "$net" --restart unless-stopped --memory 1g --memory-swap 1g -v "$c:/data" \
    -e W1GIV_LOTW_USERS=off -e W1GIV_CALLOOK=off -e W1GIV_CTY_URL=off
  # the TypeScript way with a list of units left over from the Rust way: it must start all the same (the way back)
  case $way in
    ts) set -- "$@" -e W1GIV_RUST_OWNS=solar,psk ;;
    rust) set -- "$@" -e W1GIV_SERVER=rust ;;
    alone) set -- "$@" -e W1GIV_SERVER=rust-only -e W1GIV_RUST_OWNS=solar,psk -e W1GIV_ECFR_URL=off -e W1GIV_WSPR_POLL=off ;;
  esac
  docker create "$@" "$image" >/dev/null
  docker cp "$here/test/fixtures/stations.yaml" "$c:/data/stations.yaml"
  docker start "$c" >/dev/null
  healthy

  get /api/version | grep -q '"version"' || fail "no version"
  if [ "$way" = alone ]; then
    page=$(get /)
    echo "$page" | grep -q 'wasm' || fail "/ is not the Leptos page"
    echo "$page" | grep -q '/next/' && fail "/ names files under /next/"
    for f in $(echo "$page" | grep -oE "/[A-Za-z0-9_-]+\.(js|wasm|css)" | sort -u); do
      get "$f" >/dev/null || fail "$f"
    done
    get /grids | grep -q 'wasm' || fail "a deep link"
    get /next/grids | grep -q '/next/' || fail "an old link under /next/"
    get /maps/dxcc.json >/dev/null || fail "/maps"
    get /tick.js >/dev/null || fail "/tick.js"
  else
    get / | grep -q '<div id="root">' || fail "/ is not the web app"
  fi
  notices=$(get /licenses)
  for want in TrustedQSL 'ported from satellite.js' 'Rust crates in the server'; do
    echo "$notices" | grep -q "$want" || fail "/licenses lacks $want"
  done
  docker exec "$c" tqsl-crq list >/dev/null || fail "tqsl-crq"
  # the image's own health check
  docker exec "$c" node -e "fetch('http://127.0.0.1:8080/healthz').then(r=>process.exit(r.ok?0:1)).catch(()=>process.exit(1))" || fail "the health check"
  first=$(docker exec "$c" sh -c 'tr "\0" " " < /proc/1/cmdline')

  if [ "$way" = alone ]; then
    [ "$first" = "w1giv-server serve " ] || fail "the first process is $first"
    [ -z "$(pid_of 'dist/cli.js')" ] || fail "a Node server runs"
    docker exec "$c" w1giv-server qsos >/dev/null || fail "the command line"
  elif [ "$way" = ts ]; then
    [ "$first" = "node dist/cli.js serve " ] || fail "the first process is $first"
    [ -z "$(pid_of w1giv-server)" ] || fail "the Rust server runs unasked"
    get /next/ | grep -q '<div id="root">' || fail "/next/ changed the TypeScript way"
  else
    case "$first" in "w1giv-server supervise "*) ;; *) fail "the first process is $first" ;; esac
    page=$(get /next/)
    echo "$page" | grep -q 'wasm' || fail "/next/ is not the Leptos page"
    for f in $(echo "$page" | grep -oE "/next/[A-Za-z0-9_-]+\.(js|wasm|css)" | sort -u); do
      get "$f" >/dev/null || fail "$f"
    done
    get /next/grids | grep -q 'wasm' || fail "a deep link under /next/"
    get /next/maps/dxcc.json >/dev/null || fail "/next/maps"
    token=$(docker exec "$c" sh -c 'tr "\0" "\n" < /proc/'"$(pid_of 'dist/cli.js serve')"'/environ' | sed -n 's/^W1GIV_INTERNAL_TOKEN=//p')
    [ "${#token}" = 64 ] || fail "no token was made"
    docker logs "$c" 2>&1 | grep -q "$token" && fail "the token is in the log"
    docker exec "$c" sh -c 'cat /proc/[0-9]*/cmdline 2>/dev/null | tr "\0" " "' | grep -q "$token" && fail "the token is in a command line"
  fi

  post /api/qsos '{"CALL":"K1ABC","BAND":"20m","MODE":"FT8","FREQ":"14.074","QSO_DATE":"20250601","TIME_ON":"120000","STATION_CALLSIGN":"N0CALL","MY_GRIDSQUARE":"DM79wa"}' >/dev/null || fail "writing a contact"
  logged

  # docker stop: SIGTERM reaches both, both end by themselves, nothing is killed
  began=$(date +%s)
  docker stop -t 20 "$c" >/dev/null
  took=$(($(date +%s) - began))
  code=$(docker inspect -f '{{.State.ExitCode}}' "$c")
  [ "$code" = 0 ] || fail "docker stop: exit code $code"
  [ "$took" -lt 18 ] || fail "docker stop took $took s"
  docker logs "$c" 2>&1 | grep -q 'killing it' && fail "a server had to be killed"
  echo "smoke: stopped in $took s"
  docker start "$c" >/dev/null
  healthy
  logged

  # Restart, as Settings asks it
  n=$(restarts)
  post /api/restart '{}' | grep -q '"restarting":true' || fail "restart refused"
  restarted "$n"
  logged

  if [ "$way" = rust ]; then
    for victim in 'dist/cli.js serve:TypeScript' 'w1giv-server:Rust'; do
      what=${victim%:*}
      name=${victim##*:}
      pid=$(pid_of "$what")
      # the supervisor is process 1 and holds both names in its own line, so it is never the one found
      [ -n "$pid" ] || fail "no $name process"
      n=$(restarts)
      docker exec "$c" kill -9 "$pid" || true
      restarted "$n"
      docker logs "$c" 2>&1 | grep -q "the $name server ended" || fail "no line about the $name server ending"
      logged
    done
  fi
done

# back to both other ways on what the Rust server alone wrote
c="$p-alone"
curl -sSf --max-time 10 -X PUT -H 'X-W1GIV: 1' -H 'Content-Type: application/json' -d '{"LOTW_USERNAME":"n0call"}' \
  "$(url)/api/settings" >/dev/null || fail "saving a setting"
post /api/stations '{"name":"Cabin","grid":"DN70aa","state":"CO","upload":false}' >/dev/null || fail "adding a station"
docker stop -t 20 "$c" >/dev/null
for way in typescript rust rust-only; do
  echo "smoke: back the $way way on the same data"
  on_volume "$way" "$p-alone"
  logged
  get /api/stations | grep -q '"Cabin"' || fail "the station added is gone"
  get /api/settings | grep -q '"n0call"' || fail "the setting saved is gone"
  docker rm -f "$c" >/dev/null
done
echo "smoke: passed"
