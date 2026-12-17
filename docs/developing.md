---
description: Build, test and change W1GIV, and how a change becomes a release.
---

# Developing and releasing

```sh
git clone https://github.com/gemivnet/W1GIV && cd W1GIV
corepack enable && yarn install
yarn lint && yarn typecheck && yarn test
node web/build.mjs && npx tsx scripts/dev.ts 8090    # the web app on a simulated station, http://localhost:8090
```

`scripts/dev.ts` simulates WSJT-X and a radio, so the Digital page can be tried without either. The repository's
`CLAUDE.md` maps every file; `CONTRIBUTING.md` has the rules: anything that can transmit needs a test for when it
must not, and only invented data (`N0CALL`, `K1ABC`, `DM79wa`) goes into code, tests and screenshots.

| Part | Where | Built by |
|---|---|---|
| Server and CLI | `src/` | `tsc` |
| Web app | `web/src/` (React) | `node web/build.mjs` (esbuild) |
| Station app | `station/src/` | `node station/build.mjs`; Windows exe `station/windows/sea.mjs` (a Node single executable), installer `station/windows/installer.iss` (Inno Setup) |
| Headless station image | `station/linux/` | `docker build -f station/linux/Dockerfile .` |
| Server image | `Dockerfile` | `docker build .` |
| These docs | `docs/`, `mkdocs.yml` | MkDocs Material |

## From pull request to release

1. Every pull request carries a **changeset** (`yarn changeset`): patch, minor or major, and one line for the release
   notes. A minor or major one (a new or changed feature) also updates the [features page](features.md), or CI
   refuses the pull request.
2. Checks: lint, types, tests, every page opened in a browser, both images built and smoke-tested (the headless
   station decodes a simulated FT8 signal; both are also built and run on an arm64 runner), the Windows installer built,
   installed and removed, the personal-data checks, CodeQL, dependency review and gitleaks.
3. A maintainer's pull request is approved by a workflow (`maintainer-approve.yml`) and merges once every check passes,
   when auto-merge is on (`gh pr merge --auto --squash`). Anyone else's waits for a maintainer's review, and a push
   after that review needs a new one.
4. The merge releases at once: version and changelog, a tag, both images for amd64 and arm64 on GHCR with an SBOM and
   provenance, the Windows installer, the compose files, `SHA256SUMS` signed with the project's Ed25519 key, and these
   docs. The release commit is prepared in a job that holds no secret (it installs the dependencies and takes the
   screenshots); a second job that installs nothing checks that it touches only the version, changelog, changesets and
   screenshots, then pushes it and the tag together with the release deploy key.
5. Dependabot opens an update only 7 days after it is published. Minor and patch updates merge on their own once every
   check passes; majors wait for a maintainer.

Release tags are never deleted or moved: Settings links each server to the source of the version it runs.
