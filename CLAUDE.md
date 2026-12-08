# CLAUDE.md

Backend of a self-hosted ham station manager. Node 24 + TypeScript, `node:sqlite`, ARRL TQSL in Docker.

## PUBLIC REPO: no personal data, ever

This repository is public. Never commit the operator's real name, address, email, grid squares, counties, log
contents, QSO counts, passwords, certificate files, or anything from the live database or `stations.yaml`.
Tests, fixtures, examples and screenshots use invented data only (`N0CALL`, `EN52wa`, `K1ABC`...). Commit
messages and PR text follow the same rule. Before every push: `git log origin/main..HEAD -p | grep -iE '<real
call-free identifiers you know from memory>'` must be empty. The project name and the callsign in it are fine.

## Map

| | |
|---|---|
| `src/adif.ts` | ADIF reader/writer (length-delimited; ignores LoTW's trailing `// notes`) |
| `src/config.ts` | env + `stations.yaml` (profiles: grid, dates, zones, rig, antenna, `upload`, `archive`, `tqsl_location`) |
| `src/stations.ts` | which station a QSO belongs to: grid first, dates only without a grid, else `unassigned` |
| `src/qso.ts` | normalising, mode groups, the 30-minute same-contact rule |
| `src/db.ts` | the log (`qsos`: `fields` = what sources said, `defaults` = filled from the station), LoTW's copy (`lotw_records`), watermarks and locks (`state`), `events` |
| `src/lotw/report.ts` | `lotwreport.adi` download; HTML = auth error, NUMREC mismatch = truncated |
| `src/lotw/tqsl.ts` | TQSL: `station_data` from stations.yaml, sign+upload (`tqsl -x -d -u -a compliant`), certs via helper |
| `native/tqsl-crq.cpp` | tqsllib helper: `request` (.tq5), `list`, `export` (.p12), `import` (.tq6/.p12) |
| `src/sync.ts` | pull, upload, confirm pull, stuck-upload check |
| `src/inbox.ts` | installs `.tq6`/`.p12` dropped in `W1GIV_INBOX`, writes a `.p12` backup |
| `src/server.ts` | HTTP API, serves `web/dist` at `/` (index.html for unknown paths), nightly scheduler, inbox watcher, push heartbeat |
| `src/extras.ts` | awards (DXCC/WAS from `fields.DXCC`/`STATE`), WA7BNM contest RSS (6 h cache), static file serving |
| `web/src` | React web app. `main.tsx` routes, `app.tsx` shared status/stations, `api.ts` typed client, `screens/` one file per canvas screen, `sample/` invented data for screens without a backend yet |
| `scripts/screenshots.ts` | README CLI captures from fixtures |
| `scripts/web-screenshots.ts` | every web screen as PNG from a seeded invented log at a frozen date (`W1GIV_FAKE_NOW`, `W1GIV_CONTESTS_FILE`, fake `TQSL_CRQ_BIN`); CI commits both on push to main |

## Facts the code relies on

- LoTW report: `qso_qsl=no` + `qso_qsorxsince` = accepted QSOs, `qso_qsl=yes` + `qso_qslsince` = QSLs; header
  `APP_LoTW_LASTQSORX` / `APP_LoTW_LASTQSL` are the next watermarks; `APP_LoTW_NUMREC` must equal the records.
  Wrong login = an HTML page with "Username/password incorrect" and HTTP 200.
- LoTW can hold the same contact twice (uploaded once with seconds and once rounded); the log merges them.
- TQSL is wxWidgets even with `-x`: it needs `xvfb-run`, and some paths (`-i` import) open a dialog and hang
  forever, so certificate import goes through the helper and every TQSL run has a timeout. Exit codes:
  `TQSL_EXIT` in `src/lotw/tqsl.ts` (0 ok; 8, 9, 14 = already there).
- TQSL reads `station_data` XML from `TQSLDIR`; w1giv rewrites it from `stations.yaml` on serve and before uploads.
- A `.tq6` only holds the signed certificate: the private key is the one `cert request` made in `TQSLDIR/keys`.
  Losing `TQSLDIR` without a `.p12` backup means a new certificate request.
- Archive stations never upload and the API refuses new QSOs for them; imports and LoTW downloads may still fill them.
- Merging never crosses stations: `findMatch` only looks at rows of the station `assignStation` picks. LoTW copies
  match by mode group within 30 minutes; two local logs must share the mode or be within 2 minutes.
- Station assignment reads only `fields`, never `defaults`, so `reassign` (run on every `serve` start) can move a
  QSO when `stations.yaml` changes, and re-derives `new` / `not_for_upload` from the station's flags.
- ADIF lengths are bytes; `parseAdif` works on a Buffer and `writeAdif` writes byte lengths.
- Uploads only send QSOs inside the active certificate's QSO dates (TQSL `-a compliant` would skip the rest and
  still exit 9). `w1giv requeue` puts uploaded-but-never-seen QSOs back in the queue.
- Sync, pull and upload hold a lock row in `state` (`lock.sync`, stale after 2 h), shared by CLI and server.
- Known limit: TQSL only takes the key passphrase as `-p`, so it is visible in the process list inside the host.

## Web app rules

- The UI follows the owner's design canvas screen for screen (layout, sizes, colours, copy). Shared classes live in
  `web/src/styles.css`; per-screen styles stay inline in that screen.
- Real data wherever the backend has it. A screen or panel without a backend shows example data from
  `web/src/sample/` and the `<Sample />` chip, never invented numbers passed off as real. When a backend lands,
  replace the sample import and drop the chip.
- Sample and demo data are invented, like the fixtures: no real grid, address or name.
- No em dashes and no exclamation marks in UI copy.

## Work

`yarn test`, `yarn typecheck`, `yarn screenshots`. Changing what the CLI prints changes the screenshots: run it.
Deploying an image with an unchanged tag: remove the old container before redeploying, or compose keeps it.
