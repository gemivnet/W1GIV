#!/bin/sh
# Puts a Windows job's installer among the release files: release-installers.sh <downloaded folder> <file name> <out>
# The folder must hold exactly that file: one job can then never supply a file under the other's name.
set -eu
have=$(cd "$1" && find . -mindepth 1 | sort)
if [ "$have" != "./$2" ] || [ ! -f "$1/$2" ] || [ -L "$1/$2" ]; then
  echo "$1 should hold $2 alone, it has: $have" >&2
  exit 1
fi
[ ! -e "$3/$2" ] || { echo "$3/$2 is there already" >&2; exit 1; }
mkdir -p "$3"
cp "$1/$2" "$3/$2"
