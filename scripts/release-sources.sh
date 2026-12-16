#!/bin/sh
# The headless station image and the Windows installer's optional download ship WSJT-X 3.0.2, GPL-3.0, which links
# Hamlib (LGPL/GPL) from commit d042479 (Hamlib 4.7.1). WSJT-X's source tarball does not hold Hamlib, so both are
# kept on a release of their own, sources-wsjtx-<version>, made once; every W1GIV release's SOURCES.md points at it.
# Run by release.yml (GH_TOKEN set). Changing WSJT-X's version in station/linux/Dockerfile means changing it here.
set -eu
WSJTX=3.0.2
WSJTX_SRC_SHA256=574aee4a36c58c4dfeda4f2d659e74542212d4d9c25bfc040feba47c9f2b15d7
HAMLIB=d042479a9f8095ba1a8e103a977c3614d7233cb2
tag="sources-wsjtx-$WSJTX"
if gh release view "$tag" >/dev/null 2>&1; then echo "$tag is there"; exit 0; fi
d=$(mktemp -d)
curl -fsSL -o "$d/wsjtx-$WSJTX-src.tar.gz" "https://github.com/WSJTX/wsjtx/releases/download/v$WSJTX/wsjtx-$WSJTX-src.tar.gz"
echo "$WSJTX_SRC_SHA256  $d/wsjtx-$WSJTX-src.tar.gz" | sha256sum -c -
curl -fsSL -o "$d/hamlib-$HAMLIB.tar.gz" "https://github.com/Hamlib/Hamlib/archive/$HAMLIB.tar.gz"
(cd "$d" && sha256sum -- *.tar.gz > SHA256SUMS)
cat > "$d/notes.md" <<NOTES
The complete corresponding source of the WSJT-X $WSJTX that W1GIV's headless station image installs (the official
Linux packages from https://github.com/WSJTX/wsjtx/releases/tag/v$WSJTX), and of the Hamlib it is built with
(https://github.com/Hamlib/Hamlib/commit/$HAMLIB, Hamlib 4.7.1), under their own licences (GPL-3.0; Hamlib
LGPL-2.1 and GPL-2.0). Kept here for as long as a W1GIV release ships that WSJT-X.
NOTES
gh release create "$tag" "$d"/*.tar.gz "$d/SHA256SUMS" --title "Third-party source: WSJT-X $WSJTX and Hamlib" --notes-file "$d/notes.md" --latest=false
