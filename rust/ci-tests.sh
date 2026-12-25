#!/usr/bin/env bash
# The Rust tests in groups, so CI runs the slow ones side by side (the sync tests wait on real timers: 21 minutes on a
# GitHub runner). `rest` is everything no other group names, so a new test file always runs. Usage: ci-tests.sh <group>
set -euo pipefail
cd "$(dirname "$0")"
services=(services_sync)
lotw=(lotw_sync writes_diff)
feeds=(solar_feed contests_feed sats_feed psk_feed spots_feed radio_rigs)
run() { # the files that exist among those named
  local args=() t
  for t in "$@"; do [ -f "crates/server/tests/$t.rs" ] && args+=(--test "$t"); done
  [ ${#args[@]} -gt 0 ] || { echo "no test files for this group"; exit 1; }
  ${DRY:+echo} cargo test -p w1giv-server --no-fail-fast "${args[@]}"
}
case "${1:-}" in
  services) run "${services[@]}" ;;
  lotw) run "${lotw[@]}" ;;
  feeds) run "${feeds[@]}" ;;
  rest)
    named=" ${services[*]} ${lotw[*]} ${feeds[*]} "
    others=()
    for f in crates/server/tests/*.rs; do t=$(basename "$f" .rs); [[ $named == *" $t "* ]] || others+=("$t"); done
    ${DRY:+echo} cargo test --workspace --exclude w1giv-web --exclude w1giv-server --no-fail-fast
    ${DRY:+echo} cargo test -p w1giv-server --no-fail-fast --lib --bins
    run "${others[@]}" ;;
  *) echo "usage: $0 services|lotw|feeds|rest"; exit 2 ;;
esac
