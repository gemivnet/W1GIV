#!/usr/bin/env bash
# The Rust tests in groups, so CI runs them side by side, one runner each (they wait on real timers: 53 minutes of test
# time in the server alone on a GitHub runner). Every test file of the server (crates/server/tests) is named in exactly
# one group: `check` fails otherwise, and also when the ci.yml matrix and the groups here differ. It runs before every
# group and in the required `quality` job. `rest` also runs core, station and the server's own unit tests.
# The groups are balanced by measured time (the seconds beside the slowest files, run 52448260132); put a new file in the
# one with the shortest job. Usage: ci-tests.sh <group> | check        (DRY=1 prints the cargo commands)
set -euo pipefail
cd "$(dirname "$0")"

groups=(services lotw feeds hub sstv owns rest alone)
services=(services_sync digital_forest digital_fuzz digital_hub front_second hub_boost hub_round2 lookup_providers radio_round3
  rigs_contract spots_feed writes_routes) # services_sync 244, hub_round2 69, rigs_contract 52
lotw=(lotw_sync writes_diff hub_page hub_radio hub_round2b json_numbers radio_refusals radio_round2 sats_sgp4
  wsjtx_sim upload_limits) # writes_diff 202, lotw_sync 137, hub_radio 47
feeds=(radio_rigs contract_vna digital_kept hub_join lookup_reads psk_feed station_gaps switch_back
  wsjtx_fuzz qsl_desk qsl_desk_speed) # radio_rigs 364, psk_feed 38, qsl_desk 10
hub=(hub_replay contract_writes digital_contract front_door hub_safety radio_gaps radio_retune radio_unkey sstv_diff
  sstv_gaps sstv_hold stored_text) # hub_replay 132, sstv_diff 86, sstv_gaps 71, radio_gaps 67
sstv=(sstv_safety digital_rules env_text hub_acts hub_faults hub_nothreads hub_settings locks_services perf_contract
  radio_safety solar_feed spots_fuzz tz_forms) # solar_feed 160, sstv_safety 131, hub_faults 58
owns=(owns_table contests_feed digital_busy hub_forged hub_halt locks_round3 qsl_contest radio_log radio_nothread radio_threads
  sats_feed sstv_live stored_json_guard supervise) # owns_table 192, locks_round3 72, sats_feed 68
rest=(contract digital_speed hub_held hub_job hub_live owns_internal pages_contract radio_review sats_contract
  setup_contract sstv_late station_routes) # radio_review 72, hub_live 69, sstv_late 55
alone=(alone alone_answers alone_background alone_cli alone_faults alone_pages hamalert_feed) # alone_cli 213, alone_answers 55

check() {
  local bad=0 g t f listed=" " matrix want
  for g in "${groups[@]}"; do
    local -n files="$g"
    for t in "${files[@]}"; do
      [[ $listed == *" $t "* ]] && { echo "test file $t is in two groups"; bad=1; }
      [ -f "crates/server/tests/$t.rs" ] || { echo "group $g names $t: there is no crates/server/tests/$t.rs"; bad=1; }
      listed+="$t "
    done
    unset -n files
  done
  shopt -s nullglob
  for f in crates/server/tests/*.rs crates/server/tests/*/main.rs; do
    case $f in */main.rs) t=$(basename "$(dirname "$f")") ;; *) t=$(basename "$f" .rs) ;; esac
    [[ $listed == *" $t "* ]] || { echo "$f is in no group of rust/ci-tests.sh: add it to one"; bad=1; }
  done
  shopt -u nullglob
  matrix=$(sed -n 's/^ *group: *\[\(.*\)\] *$/\1/p' ../.github/workflows/ci.yml | tr -d ' ' | tr ',' '\n' | sort | xargs)
  want=$(printf '%s\n' "${groups[@]}" | sort | xargs)
  [ "$matrix" = "$want" ] || { echo "the rust-tests matrix in ci.yml is [$matrix], the groups here are [$want]"; bad=1; }
  return $bad
}

run() {
  local args=() t
  for t in "$@"; do args+=(--test "$t"); done
  ${DRY:+echo} cargo test -p w1giv-server --no-fail-fast "${args[@]}"
}

g="${1:-}"
if [ "$g" = check ]; then check && echo "every server test file is in one group, and ci.yml runs every group"; exit; fi
[[ " ${groups[*]} " == *" $g "* ]] || { echo "usage: $0 $(IFS='|'; echo "${groups[*]}")|check"; exit 2; }
check
if [ "$g" = rest ]; then
  ${DRY:+echo} cargo test --workspace --exclude w1giv-web --exclude w1giv-server --no-fail-fast
  ${DRY:+echo} cargo test -p w1giv-server --no-fail-fast --lib --bins
fi
declare -n files="$g"
run "${files[@]}"
