#!/bin/sh
# Prints the release asset station-images.txt: one line "tag digest" per station image, the digest of the multi-arch
# index. It goes into SHA256SUMS, which is signed, and install-station.sh and the updater run only what it lists.
#   ./scripts/release-station-images.sh 1.2.3 ghcr.io/owner [rust] > out/station-images.txt
set -eu
usage() { echo "usage: $0 X.Y.Z ghcr.io/owner [rust]" >&2; exit 2; }
[ $# -eq 2 ] || { [ $# -eq 3 ] && [ "$3" = rust ]; } || usage
tags=$1
[ $# -eq 2 ] || tags="$1 $1-rust"
for tag in $tags; do
  manifest=$(docker buildx imagetools inspect --format '{{json .Manifest}}' "$2/w1giv-station:$tag")
  digest=$(printf '%s' "$manifest" | jq -r .digest)
  [ ${#digest} -eq 71 ] && printf '%s\n' "$digest" | grep -Eqx 'sha256:[0-9a-f]{64}' ||
    { echo "no digest for $2/w1giv-station:$tag: '$digest'" >&2; exit 1; }
  echo "$tag $digest"
done
