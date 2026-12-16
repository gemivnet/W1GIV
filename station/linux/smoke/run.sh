#!/bin/sh
# CI's smoke test of the headless station image (see smoke.py): run.sh <image>
set -eu
img="$1"; here=$(cd "$(dirname "$0")" && pwd)
docker run --rm "$img" self-test
docker run --rm "$img" version
docker run --rm -v "$here/smoke.py:/smoke.py:ro" "$img" python3 /smoke.py
