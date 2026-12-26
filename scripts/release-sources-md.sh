#!/bin/sh
# Writes SOURCES.md for a release: where the source of everything in the images is. release-sources-md.sh <version> <registry/owner> [rust]
# (rust: this release has the Rust station image)
set -eu
V="$1" REG="$2" RUST="${3:-}" REPO=https://github.com/gemivnet/W1GIV
pkgs() { docker run --rm --entrypoint dpkg-query "$1" -W -f '${source:Package} ${source:Version}\n' | sort -u | grep -v '^wsjtx ' | sed 's/^/- /'; }
cat <<MD
# Source code of W1GIV $V and what it ships

- **W1GIV** (AGPL-3.0 with the TrustedQSL linking permission): $REPO/tree/v$V
- **WSJT-X 3.0.2 and Hamlib 4.7.1** (in the station image; the Windows installer can download WSJT-X): the release
  [sources-wsjtx-3.0.2]($REPO/releases/tag/sources-wsjtx-3.0.2)
- **Node.js** (in both images and in w1giv-station.exe): https://github.com/nodejs/node/tree/$(node -p process.version)
- **npm packages** bundled into the web app and the station app: their source is on npmjs.com at the versions named in
  THIRD_PARTY_NOTICES.txt.
- **Rust crates** in the server, the web app and the Rust station app: their source is on crates.io at the versions
  named in THIRD_PARTY_NOTICES.txt.
- **Debian packages** in the images, by source package and version. Each one's source is in the Debian archive, and
  every version ever published stays on https://snapshot.debian.org/package/<name>/<version>/. Their licences are in
  /usr/share/doc/<package>/copyright inside the image. (WSJT-X is the official build, not Debian's: see above.)

## $REG/w1giv:$V

$(pkgs "$REG/w1giv:$V")

## $REG/w1giv-station:$V

$(pkgs "$REG/w1giv-station:$V")
MD
[ -z "$RUST" ] || cat <<MD

## $REG/w1giv-station:$V-rust

$(pkgs "$REG/w1giv-station:$V-rust")
MD
