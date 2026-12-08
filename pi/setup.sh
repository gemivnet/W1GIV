#!/usr/bin/env bash
# W1GIV shack Pi setup: installs hamlib, finds the radios' serial ports and the IC-7100's USB audio codec, and runs
# one rigctld per radio as a systemd service listening on the LAN. Safe to run again after any change to rigs.conf.
#
#   sudo ./setup.sh              use rigs.conf next to this script (rigs.conf.example if there is none)
#   sudo ./setup.sh my.conf      use another file
#   ./setup.sh --list            only show serial devices and audio cards, change nothing
#
# Optional: ALLOW_FROM=<server IP or subnet> opens the rigctld ports to that address only, when ufw is installed.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
MARK="# managed-by: w1giv-pi-setup"
UNIT_DIR=/etc/systemd/system

say() { printf '%s\n' "$*"; }
warn() { printf 'warning: %s\n' "$*" >&2; }

list_serial() {
  say "Serial devices (/dev/serial/by-id):"
  if compgen -G "/dev/serial/by-id/*" >/dev/null; then
    for d in /dev/serial/by-id/*; do say "  $d -> $(readlink -f "$d")"; done
  else
    say "  none. Is the radio on and its USB cable plugged in?"
  fi
}

# Print the USB audio codec cards (the IC-7100's PCM2901/2903 shows up as "USB Audio CODEC").
list_audio() {
  say "USB audio codecs (ALSA):"
  local found=0
  if [[ -r /proc/asound/cards ]]; then
    while IFS= read -r line; do
      if [[ $line =~ ^[[:space:]]*([0-9]+)[[:space:]]\[([^[:space:]]+)[[:space:]]*\]:[[:space:]](.*)$ ]]; then
        local idx="${BASH_REMATCH[1]}" id="${BASH_REMATCH[2]}" desc="${BASH_REMATCH[3]}"
        if [[ $desc == *CODEC* || $id == CODEC* ]]; then
          say "  card $idx: $desc"
          say "    audio device: hw:CARD=$id,DEV=0   (plughw:CARD=$id,DEV=0 lets ALSA convert rates)"
          found=1
        fi
      fi
    done < /proc/asound/cards
  fi
  [[ $found == 1 ]] || say "  none found. The IC-7100's codec appears when its USB cable is in and the radio is on."
}

if [[ ${1:-} == --list ]]; then list_serial; list_audio; exit 0; fi
[[ $EUID -eq 0 ]] || { say "Run as root: sudo $0 $*"; exit 1; }

CONF="${1:-$HERE/rigs.conf}"
[[ -f $CONF ]] || CONF="$HERE/rigs.conf.example"
say "Using $CONF"

# 1. hamlib (rigctld, rigctl) and ALSA tools
pkgs=()
command -v rigctld >/dev/null || pkgs+=(libhamlib-utils)
command -v arecord >/dev/null || pkgs+=(alsa-utils)
if ((${#pkgs[@]})); then
  say "Installing ${pkgs[*]}"
  apt-get update -qq
  DEBIAN_FRONTEND=noninteractive apt-get install -y -qq "${pkgs[@]}"
fi
RIGCTLD="$(command -v rigctld)"
say "$("$RIGCTLD" --version 2>/dev/null | head -1)"

list_serial
list_audio

# 2. read rigs.conf
declare -a NAMES=() LINES=()
declare -A DEV_OF=() PORT_SEEN=()
while read -r name model device baud civ port _rest; do
  [[ -z ${name:-} || $name == \#* ]] && continue
  if [[ ! $name =~ ^[a-z0-9_-]+$ ]]; then warn "skipping '$name': use lower case letters, digits, - or _"; continue; fi
  if [[ -z ${port:-} ]]; then warn "skipping $name: needs name model device baud civ port"; continue; fi
  if [[ -n ${PORT_SEEN[$port]:-} ]]; then warn "skipping $name: port $port is already used by ${PORT_SEEN[$port]}"; continue; fi
  if [[ $device == auto:* ]]; then
    pat="${device#auto:}"
    mapfile -t hits < <(compgen -G "/dev/serial/by-id/*" | grep -F -- "$pat" || true)
    if ((${#hits[@]} == 1)); then device="${hits[0]}"
    elif ((${#hits[@]} == 0)); then warn "$name: no /dev/serial/by-id entry contains '$pat' yet; the service will wait for it"; device="/dev/serial/by-id/MISSING-$pat"
    else warn "$name: several by-id entries contain '$pat', put the full path in rigs.conf:"; printf '    %s\n' "${hits[@]}" >&2; continue
    fi
  fi
  PORT_SEEN[$port]=$name
  NAMES+=("$name")
  LINES+=("$name $model $device $baud $civ $port")
  DEV_OF[$name]=$device
done < "$CONF"

# Radios on one shared serial device (one CI-V bus) cannot have rigctld open at the same time.
declare -A FIRST_ON=() CONFLICTS=()
for n in "${NAMES[@]}"; do
  d=${DEV_OF[$n]}
  for m in "${NAMES[@]}"; do
    [[ $m != "$n" && ${DEV_OF[$m]} == "$d" ]] && CONFLICTS[$n]+=" rigctld-$m.service"
  done
  [[ -z ${FIRST_ON[$d]:-} ]] && FIRST_ON[$d]=$n
done

# 3. one unit per radio
changed=0
CHANGED_UNITS=()
for line in "${LINES[@]}"; do
  read -r name model device baud civ port <<<"$line"
  unit="$UNIT_DIR/rigctld-$name.service"
  args="-m $model -r $device -s $baud"
  [[ $civ != - ]] && args+=" -c $civ"
  args+=" -T 0.0.0.0 -t $port"
  body="[Unit]
Description=hamlib rigctld for $name (port $port)
$MARK
After=network-online.target
Wants=network-online.target
StartLimitIntervalSec=0${CONFLICTS[$name]:+
Conflicts=${CONFLICTS[$name]# }}

[Service]
# The radio's USB serial port only exists while the radio is on: rigctld exits without it, systemd retries.
ExecStart=$RIGCTLD $args
Restart=always
RestartSec=10
DynamicUser=yes
SupplementaryGroups=dialout

[Install]
WantedBy=multi-user.target
"
  if ! printf '%s' "$body" | cmp -s - "$unit"; then
    printf '%s' "$body" > "$unit"
    say "wrote $unit"
    changed=1
    CHANGED_UNITS+=("rigctld-$name.service")
  fi
done

# Remove units for radios no longer in rigs.conf.
for u in "$UNIT_DIR"/rigctld-*.service; do
  [[ -f $u ]] || continue
  grep -qF "$MARK" "$u" || continue
  n="$(basename "$u" .service)"; n="${n#rigctld-}"
  if [[ ! " ${NAMES[*]} " == *" $n "* ]]; then
    systemctl disable --now "rigctld-$n.service" 2>/dev/null || true
    rm -f "$u"
    say "removed rigctld-$n.service (not in $CONF)"
    changed=1
  fi
done

((changed)) && systemctl daemon-reload

for n in "${NAMES[@]}"; do
  svc="rigctld-$n.service"
  if [[ ${FIRST_ON[${DEV_OF[$n]}]} == "$n" ]]; then
    systemctl enable "$svc" >/dev/null 2>&1
    if [[ " ${CHANGED_UNITS[*]:-} " == *" $svc "* ]]; then systemctl restart "$svc"; else systemctl start "$svc"; fi
  else
    systemctl disable "$svc" >/dev/null 2>&1 || true
    say "$svc shares ${DEV_OF[$n]} with rigctld-${FIRST_ON[${DEV_OF[$n]}]}: start it by hand when you use that radio (systemctl start $svc)"
  fi
done

# 4. firewall (optional)
if [[ -n ${ALLOW_FROM:-} ]] && command -v ufw >/dev/null; then
  for line in "${LINES[@]}"; do
    read -r name _ _ _ _ port <<<"$line"
    ufw allow from "$ALLOW_FROM" to any port "$port" proto tcp comment "rigctld $name" >/dev/null
  done
  say "ufw: rigctld ports open to $ALLOW_FROM"
fi

# 5. check
sleep 2
say ""
say "Status:"
for line in "${LINES[@]}"; do
  read -r name model device baud civ port <<<"$line"
  state="$(systemctl is-active "rigctld-$name.service" 2>/dev/null || true)"
  freq="$(timeout 5 rigctl -m 2 -r "127.0.0.1:$port" f 2>/dev/null | head -1 || true)"
  say "  $name: service $state, port $port, frequency ${freq:-no answer}"
done
say ""
say "Set each radio's rigctld address in W1GIV (Rigs, Edit) to one of these with its port, e.g. <address>:4532:"
for ip in $(hostname -I 2>/dev/null); do say "  $ip"; done
