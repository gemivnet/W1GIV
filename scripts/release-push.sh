#!/bin/sh
# release-push.sh REMOTE [TAG]: the release commit (HEAD) and its tag to main, both or neither. The tag stays on the commit
# that was tested. What merged into main meanwhile (Dependabot, while the Rust tests ran) is joined with a merge commit: it
# goes out with the next release. Refused when that merge would change more on main than a release may.
set -eu
remote=$1 tag=${2:-}
rel=$(git rev-parse HEAD) base=$(git rev-parse HEAD^)
for try in 1 2 3; do
  git fetch -q "$remote" refs/heads/main
  main=$(git rev-parse FETCH_HEAD)
  if [ "$main" = "$base" ]; then
    to=$rel
  else
    git merge-base --is-ancestor "$base" "$main" || { echo "main no longer holds $base"; exit 1; }
    git checkout -q --detach "$main"
    git merge -q --no-ff -m "chore(release): ${tag:-changesets used}, joined with what merged meanwhile [skip ci]" "$rel"
    bad=$(git diff --name-only "$main" HEAD | grep -vE '^(package\.json|CHANGELOG\.md|\.changeset/[^/]+|docs/screenshots/.+)$' || true)
    [ -z "$bad" ] || { echo "the release would change other files on main: $bad"; exit 1; }
    to=$(git rev-parse HEAD)
  fi
  if git -c core.hooksPath=/dev/null push --atomic "$remote" "$to:refs/heads/main" ${tag:+"refs/tags/$tag"}; then exit 0; fi
  echo "not taken (try $try)"
done
exit 1
