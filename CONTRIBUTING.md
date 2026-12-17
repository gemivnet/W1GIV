# Contributing to W1GIV

Thank you for helping. A few rules keep the project safe to run on the air and safe to publish.

## Before you start

- **Transmitting is the dangerous part.** Anything that can key a radio needs a test that proves when it does and when
  it does not. Never test against a live radio: use `scripts/dev.ts` (a simulated station) or WSJT-X with Rig set to
  None.
- **No personal data.** This repository is public. Tests, fixtures, screenshots and examples use invented data only
  (`N0CALL`, `K1ABC`, `DM79wa`...): no real call sign's record, grid, address, name or log. Commit messages too.
- **UI copy:** plain sentences, no em dashes, no exclamation marks.

## Working on it

```bash
corepack enable && yarn install
yarn lint && yarn typecheck && yarn test
node web/build.mjs && npx tsx scripts/dev.ts 8090    # the web app on a simulated station
```

The station app is in `station/` (`node station/build.mjs`), its Windows host in `station/windows/host.ps1`, the
headless Linux station image in `station/linux/`. The repository's `CLAUDE.md` maps every file.

## Pull requests

- Every pull request needs a **changeset**: run `yarn changeset`, pick patch, minor or major, and write one line a user
  would understand. It becomes the release note. A change with nothing for users still needs one
  (`yarn changeset --empty`).
- A new or changed feature (a minor or major changeset) also updates `docs/features.md`, the list of everything W1GIV
  does, published at https://w1giv.com/features/. CI refuses the pull request otherwise.
- Every merged pull request is released at once: version bump, images, Windows installer and release notes.
- Checks that must pass: lint, types and tests, the personal-data check, both images with their smoke tests, the
  Windows build, and the security scans.
- Pull requests from the maintainers merge on their own once every check passes. Others wait for a maintainer's
  review.

## Licence

W1GIV is AGPL-3.0 with the TrustedQSL linking permission in `LICENSE-EXCEPTION.txt`. By sending a pull request you
agree that your work is published under the same terms.
