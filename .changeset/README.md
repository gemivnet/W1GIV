# Changesets

Every pull request carries one changeset: a small Markdown file here saying what changed for someone running W1GIV,
and whether that is a patch, minor or major change. Make one with `yarn changeset`, or write it by hand:

```md
---
"w1giv": minor
---

Digital: the band list shows only the bands the active rig can work.
```

When the pull request is merged, the release workflow turns the waiting changesets into a version number, a
CHANGELOG.md entry, a git tag, Docker images and a GitHub Release. A change nobody running W1GIV would notice (tests,
CI, docs typos) still needs one: `yarn changeset --empty`.

A minor or major changeset means a new or changed feature: the same pull request also updates `docs/features.md`, the
list of everything W1GIV does (https://w1giv.com/features/). CI refuses it otherwise.
