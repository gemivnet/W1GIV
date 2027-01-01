# CLAUDE.md

Self-hosted ham station manager: server (Node 24 + TypeScript, `node:sqlite`, tqsllib), web app, and a station app for
the computer beside the radio (Windows installer, headless Linux image). Released on every merge.

## PUBLIC REPO: no personal data, ever

This repository is public. Never commit the operator's real name, address, email, grid squares, counties, log
contents, QSO counts, passwords, certificate files, or anything from the live database or `stations.yaml`.
Tests, fixtures, examples and screenshots use invented data only (`N0CALL`, `DM79wa`, `K1ABC`...). Commit
messages and PR text follow the same rule. Before every push: `git log origin/main..HEAD -p | grep -iE '<real
call-free identifiers you know from memory>'` must be empty. The project name and the callsign in it are fine.

## Publishing, deploying, operating

The owner's private `w1giv` skill holds the publish and deploy scripts, the on-air safety rules and how to look into a
contact: load it before changing anything that can transmit, and before any push (local `main` is never pushed).

Every change reaches `main` through a pull request (rulesets: all checks green, one approval; `maintainer-approve.yml`
approves the maintainer's own, guests wait), carrying a changeset (`yarn changeset`). The merge is released at once by
`release.yml`: version and CHANGELOG, screenshots, tag `vX.Y.Z` (pushed with the `RELEASE_DEPLOY_KEY` deploy key, the
only actor that may push to main, loaded only in the `version` job, which installs nothing and pushes only what the secret-free
`prepare` job's patch may touch), GHCR images `w1giv` and `w1giv-station` (amd64, arm64), the Windows installer,
`SHA256SUMS` signed with the Ed25519 key in `RELEASE_SIGNING_KEY` (both keys live in the environment `release`, usable from `main` only; public half pinned in `station/src/release-key.ts`),
and the docs site while the repo variable `DOCS_LIVE` is `true`. Release tags are never deleted or moved: servers link
to the source of the version they run. Private-pattern check: the `PII_PATTERNS` secret, `private-data.yml`.

## Map

| | |
|---|---|
| `src/adif.ts` | ADIF reader/writer (length-delimited; ignores LoTW's trailing `// notes`) |
| `src/config.ts` | env + `stations.yaml` (profiles: grid, dates, zones, rig, antenna, `upload`, `archive`, `tqsl_location`) |
| `src/stations.ts` | which station a QSO belongs to: grid first, dates only without a grid, else `unassigned` |
| `src/qso.ts` | normalising, mode groups, the 30-minute same-contact rule |
| `src/db.ts` | the log (`qsos`: `fields` = what sources said, `defaults` = filled from the station), LoTW's copy (`lotw_records`), watermarks and locks (`state`), `events` |
| `src/lotw/report.ts` | `lotwreport.adi` download; HTML = auth error, NUMREC mismatch = truncated |
| `src/lotw/tqsl.ts` | `station_data` from stations.yaml; `tqsl-crq sign` then gzip + POST to LoTW; certs via the helper |
| `src/qrzlog/` | QRZ Logbook: one book per station (`QRZ_LOGBOOKS=station=key,...`), INSERT/REPLACE/DELETE per QSO, FETCH confirmed; `qrz_*` columns and `qrz_deletes` (trigger on delete or station move). Confirmed means: Awards page LoTW, QRZ or either (its choice); Map the same plus Club Log (a Club Log match, map only; its Both choice was removed 2026-12-21, the API still takes `via=all`); Digital (chips, Looking for "New or unconfirmed", Call next) only when LoTW and QRZ have both confirmed, and the chip names what is missing |
| `src/clublog/` | Club Log REST API (`CLUBLOG_TOKEN`, Bearer): every QSO of every profile to the log of the profile's callsign, batches of 100 (`/qso/batch`), state in `clublog_qsos` (kept after a QSO is deleted so its qsoid can come off) and `clublog_deletes`; each run diffs the log against it by record hash, so no edit path has to tell it. Matches are shown on the QSO, in the Logbook's Club Log column and filter (`?clublog=matched|unmatched|error`) and as the Map's "Confirmed by: Club Log" (map only), never counted for awards or Digital. 401 stops automatic runs until the token changes; more than 25 or 5% gone at once are held |
| `src/hamqth/` | HamQTH API v2 (`HAMQTH_API_KEY`, else `HAMQTH_USERNAME`/`HAMQTH_PASSWORD`): every QSO to the log of the profile's callsign, nightly or by hand only, never after each contact (the owner, 2026-12-19: HamQTH emails about an uploaded file). Diffed by hash like Club Log, state in `hamqth_qsos`. No ids there: a QSO is call, date, minute, band and submode (`key`). Over 200 changes go as one file, which REPLACES the log there and keeps duplicates, so only for a log W1GIV filled (`hamqth.<call>.log` = `ours`, from `/verify` at first contact). `/verify` matches shown only, never counted |
| `src/wrl/` | World Radio League API v1 (`WRL_API_KEY`, free account): a logbook per station profile, named after it (the owner, 2026-12-19: a logbook per location wherever a service has several; one profile: the default or only logbook first), nightly or by hand only. A QSO whose profile changes is deleted from the old logbook and posted to the new one (`wrl_qsos.book`; the API cannot move one). Diffed against the contact as last sent (`wrl_qsos.sent`), ids kept in `wrl_id`. POST, PATCH (only changes; null empties a field) and DELETE one at a time; over 200 new ones, or any without FREQ, as an ADIF import, then the log there is listed for the ids. It refuses duplicates within 15 minutes (409 with the id). Always send MY_GRIDSQUARE: left out, it fills in the profile's grid. Its confirmations are not in the API |
| `native/tqsl-crq.cpp` | tqsllib helper: `request` (.tq5), `list`, `export` (.p12), `import` (.tq6/.p12) |
| `src/sync.ts` | pull, upload, confirm pull, stuck-upload check |
| `src/inbox.ts` | installs `.tq6`/`.p12` dropped in `W1GIV_INBOX`, writes a `.p12` backup |
| `src/server.ts` | HTTP API, serves `web/dist` at `/` (index.html for unknown paths), nightly scheduler, inbox watcher, push heartbeat |
| `src/extras.ts` | awards (DXCC entity from the ADIF field, else the cty resolver; WAS, WAZ, VUCC, by rig), WA7BNM contest RSS (6 h cache), `clock()` (honours `W1GIV_FAKE_NOW`), static file serving |
| `src/features/` | one module per feature (`types.ts`: `schema`, `routes`, `start`), listed in `index.ts`, mounted by server.ts, schemas applied by the CLI. lookup (local FCC build, callook, QRZ XML, cty), dxcc (AD1C cty.csv), solar (N0NBH), spots (DX cluster, POTA, RBN), sats (CelesTrak + SatNOGS, satellite.js), nets (net directory and hamfest sheets, own nets, check-ins), rigs/ (inventory, memories, rigctld client, antenna lab, WSPR A/B; `fit.ts`: radio profiles, what fits a channel, short names, home point) |
| `src/features/wsjtx.ts` | the WSJT-X UDP link: status, decodes, replies, the number of tries, late answers, what is logged and what is held |
| `src/features/cqrun.ts` | calling CQ again after each contact: when to, when that ends |
| `src/features/queuenext.ts` | Queue next: a station clicked during a contact, or while it works someone else, is called once both are over (one queued, newest click wins; a busy station is waited on 3 min) |
| `src/features/part97.ts`, `part97-notes.ts` | the Part 97 page (`/rules`): 47 CFR 97 from the eCFR API (needs `Accept-Encoding: gzip`), cached in `part97_*`, refreshed weekly; station notes per section, checked against the rule text |
| `src/features/rxwidth.ts` | keeps the radio's receive filter at 3 kHz while WSJT-X runs FT8 or FT4 |
| `src/features/sstv/` | SSTV, a tab of Digital: `modes.ts` (14 modes from the Dayton paper, VIS, the MMSSTV/QSSTV FSK ID), `encode.ts` (12 kHz PCM, WAV), `decode.ts` (VIS, sync search on the fitted line rate, slant fit, mistuning, FSK ID), `index.ts` (Switch to SSTV holds WSJT-X through `hub.holds` and tunes the band's frequency in PKTUSB; Back to FT8 restores; a send holds the rig lease `the SSTV sender`, the station app keys over its rigctld and plays the WAV, Halt and Stop also unkey from the server; the ISS through doppler.ts `listen`, receive only). Pictures in `sstv_images`, photos in `sstv_photos`, kept forever. `src/idle.ts` counts a sent picture as a transmission |
| `src/features/digital/` | Digital page advice: who hears us (`hears`), award reasons (`awards`), chance of an answer (`chance`), who to call (`rank`), a power to try (`power`), the contact under way (`strip`), how tries went (`tries`). Advice only |
| `src/features/noise.ts`, `noiseaudio.ts` | Noise page: an HF scan on request (receive only, tuner in bypass, all put back), the FT8-gap log, and the receive audio from the station app as a second meter |
| `src/features/boost.ts`, `perf.ts`, `grids.ts` | double power for a repeated report; station performance; the grid squares for the Map page and Digital |
| `src/features/maps.ts` | the Map page (`/grids`): contacts and heard stations by grid, DXCC, CQ zone, ITU zone, state and province; `heard_daily` sums what we decoded (perf_rx) and who heard us (PSK Reporter, WSPRnet) per day |
| `scripts/build-maps.ts` | writes the outlines in `web/public/maps/` (Natural Earth, HB9HIL zones under MIT: keep `LICENSE-zones.txt`); its DXCC table was checked entity by entity, so re-check after changing it |
| `station/` | the station app (`station/src`, one TypeScript program): pairs with the server, takes its settings from it, starts rigctld and WSJT-X when the radio's USB appears and stops them when it goes, writes WSJT-X.ini only while WSJT-X is closed, presses Enable Tx, Hold Tx Freq, Halt and the Tx frequency, drive level, noise meter, NanoVNA, presses Halt after 60 s without the server, updates itself only when idle and only from a signed SHA256SUMS. `station/windows/`: `host.ps1` (JSON-lines PowerShell host with the C# for volume, UI Automation, focus guard, waveIn, NanoVNA), `sea.mjs` (Node single executable), `installer.iss` (Inno Setup, per user, no admin, so silent updates never prompt), `legacy/` (the old scripts). rigctld itself listens only on a random loopback address; the app serves the rigctld port and passes on rig commands line by line (`station/src/guard.ts`, `rust/crates/station/src/guard.rs`: a command the server or WSJT-X newly sends must pass its table), with `unkey-watch` (`watch.ts`, `watch.rs`), a child run from a copy of the program, beaten to every second, that unkeys when the app dies or hangs (and ends a hung one). `station/linux/`: the headless image (official WSJT-X 3.0.2 deb, Xvfb, PulseAudio, AT-SPI via `atspi.py`), `install-station.sh` (host updater: systemd path unit on `desired-version`), `smoke/` (CI: decode a simulated FT8 CQ and every press, Rig None). `station/src/civ.ts`: a CI-V bus (CT-17) shared by the old Icoms, each served as its own rigctld port from 4533 (receive and memory only, nothing on it can transmit; `test/civ.test.ts` on a simulated bus). `station/tools/w1giv-noise-mac.py`: the site's noise sweep from a Mac on the radio's USB, posts to `/api/noise/import` (`test/noise-mac.test.ts`) |
| `rust/crates/server/src/routes/desk/`, `core/src/qsl_{words,who,card}.rs`, `web/src/components/qsl/` | the paper card manager (`/next/qsl`, `/api/qsl/desk/`, Rust only): who replies (words, verdict, score), send list, marks (only the operator sets them), copy sheet, the stages of a card (QSOs, To write, To mail, Waiting, Received: `Card::state()` in `desk/data.rs` puts each card in exactly one, and counts are the lengths of those lists), scans in `data/qsl-files`, paper awards, background QRZ reading (`worker.rs`). Its tables (`store.rs`) are made on first use, have no foreign keys and leave `SCHEMA_VERSION` alone. Tests: `tests/qsl_desk.rs`, browser flow `web/tests/qsl-flow.mjs` |
| `rust/crates/{core,server}/src/hamalert.rs`, `web/src/components/hamalert.rs` | HamAlert (Rust only): the telnet feed `hamalert.org:7300` (`login:`, `password:`, `set/json`, one JSON alert a line) as spot source `hamalert` in the unit `spots`; off until `HAMALERT_USERNAME`/`HAMALERT_PASSWORD` are set, read again every 15 s; a refused login waits for a change. `/api/spots/status` lists it only once a login is set (the TypeScript server has none). The web app polls it once for every page: sound (`AlertKind::HamAlert`), desktop notice, Digital's "HamAlert" chip. Tests: `tests/hamalert_feed.rs` against a fake server (`W1GIV_HAMALERT_ADDR`) |
| `web/src/components/rxaudio.rs`, `station/src/agent.ts` `audio` | the receive audio meter (Digital) and top-bar dot from `/api/noise/audio`; dead = the PC reports but its last level is over 8 s older. The station apps (TypeScript and Rust, Windows only: `can_restart_sound_card`) restart the radio's USB sound card after 45 s without an audio block, through the task `\W1GIV\Restart radio sound card` that `station/windows/allow-sound-card-restart.ps1` registers once as administrator: `pnputil /restart-device` on one fixed instance, task security read and run for the user, no PowerShell at run time (a module path the user can write would hand over administrator rights). The app runs unelevated and only starts it, waiting for its result (`CARD_SCRIPT`, `cardResult`). Meanwhile `ptt` refuses and the guard is closed; state `restarted` until audio comes, then `ok`; never keyed, every 10 min at most, 3 an hour. The server writes each change of the `audio` job to `events` with the last transmission (`radio/station.rs`) |
| `src/privileges.ts` | US data segments by license class (97.301, 97.305(c)); `W1GIV_LICENSE_CLASS`. wsjtx.ts turns Enable Tx off outside them and halts a transmission starting outside; Tune uses the same class |
| `src/settings.ts`, `src/features/setup.ts`, `src/features/station.ts` | settings store (env wins; secrets AES-256-GCM with `data/secret.key`), the setup wizard's state and the operator warning acceptance (`operator.ack`), station pairing and hello |
| `src/schema.ts` | `PRAGMA user_version`: an older log is copied to `backups/` before a newer W1GIV changes it; a newer log is refused |
| `docs/`, `mkdocs.yml`, `overrides/` | the w1giv.com docs site (MkDocs Material); analytics only on the live host, never with GPC (`docs/assets/javascripts/analytics.js`) |
| `deploy/` | `compose.yaml` and `.env.example` for users (release assets) |
| `scripts/notices.mjs`, `notices/` | THIRD_PARTY_NOTICES.txt (served at `/licenses`); `sign-sums.mjs`, `release-sources*.sh` for releases |
| `web/src/legal/texts.ts` | the control operator, no-login, non-US and CQ texts, shared by the wizard, Digital, README, docs and installer |
| `scripts/dev.ts` | a simulated station (WSJT-X and radio) to try the page on; build `web/dist` first |
| `src/geo.ts` | Maidenhead to lat/lon, great-circle distance and bearing |
| `pi/` | shack Pi kit: `setup.sh` writes one rigctld systemd unit per radio in `rigs.conf` |
| `web/src` | React web app. `main.tsx` routes, `app.tsx` shared status/stations, `api.ts` typed client, `api/<feature>.ts` feature clients, `screens/` one file per canvas screen, `mock/` invented data for panels without a backend yet, `sources.ts` the real/mock registry |
| `scripts/screenshots.ts` | README CLI captures from fixtures |
| `scripts/web-screenshots.ts` | every web screen as PNG from a seeded invented log at a frozen date (`W1GIV_FAKE_NOW`, `W1GIV_CONTESTS_FILE`, fake `TQSL_CRQ_BIN`); CI commits both on push to main |

## Facts the code relies on

- LoTW report: `qso_qsl=no` + `qso_qsorxsince` = accepted QSOs, `qso_qsl=yes` + `qso_qslsince` = QSLs; header
  `APP_LoTW_LASTQSORX` / `APP_LoTW_LASTQSL` are the next watermarks; `APP_LoTW_NUMREC` must equal the records.
  Wrong login = an HTML page with "Username/password incorrect" and HTTP 200.
- WSJT-X's Status `txMessage` is the message sent LAST until the next transmission starts (`m_currentMessage`, set in
  guiUpdate): it never says what goes out next. Anything that needs "are we calling X" uses `inst.answered` too.
- Every UI Automation call that changes WSJT-X (any pattern: Invoke, SetValue) makes it take the foreground about 20 ms
  later; reading does not. The PC helper hands the foreground back within 1 to 2 ms (`W1Focus` in w1giv-tx-audio.ps1).
- Answers go out on a clear spot because Hold Tx Freq is ticked in WSJT-X (the PC helper ticks it when the server asks).
  With it ticked EVERY UDP Reply turns Enable Tx on, so nothing may send one that is not meant to transmit, and a 73 that
  ends our contact is never answered (WSJT-X 3.0.2 would keep the click and key on a later message). The box must be
  pressed, not toggled: WSJT-X restores its own copy on a mode change, updated only by a click.
- Any Reply, Tx button click (a Configure with generate, a free text sent) or Tx frequency change that reaches WSJT-X
  while it transmits restarts that transmission with the new message (`if(m_transmitting) m_restart=true`; ALL.TXT then
  holds two Tx lines for one slot). So nothing may answer another station while a report or RR73 is going out or is
  next (`exchangeWith` in queuenext.ts): a click then is queued. Our `sent` and perf_tx follow such a restart.
- A UDP Configure with "generate messages" set clicks WSJT-X 3.0's Generate Std Msgs button, which queues a click on
  Tx1 (`QTimer::singleShot(0, ...)`). A Reply sent right after it can be undone by that click, so a Configure that
  comes before a Reply never sets it; processMessage writes the messages for the new call itself.
- The Linux installer and host updater run only an image digest listed in the release asset `station-images.txt`
  (`scripts/release-station-images.sh`), which the signed `SHA256SUMS` must cover: a release without it is refused.
- yarn.lock has no checksum for `@esbuild/<platform>`: `scripts/check-esbuild.mjs` checks the installed one against the
  hashes in the `esbuild` package before each build. Install scripts are off (`.yarnrc.yml`).
- LoTW can hold the same contact twice (uploaded once with seconds and once rounded); the log merges them.
- The TQSL program is not used at all. It is wxWidgets even with `-x`: `-i` opens a dialog and hangs, and 2.8.1's
  batch signing builds a progress dialog and segfaults without a window (2026-12-08, even under xvfb). Everything
  goes through `tqsl-crq` (tqsllib): request, list, export, import and `sign`; the server gzips the signed log and
  posts it to `https://lotw.arrl.org/lotw/upload` (field `upfile`, answer `<!-- .UPL. accepted -->`). Exit codes
  follow TQSL's: `TQSL_EXIT` in `src/lotw/tqsl.ts`.
- TQSL reads `station_data` XML from `TQSLDIR`; w1giv rewrites it from `stations.yaml` on serve and before uploads.
- A `.tq6` only holds the signed certificate: the private key is the one `cert request` made in `TQSLDIR/keys`.
  Losing `TQSLDIR` without a `.p12` backup means a new certificate request.
- Nothing the station collects is pruned (the operator, 2026-12-12: "keep all data forever"): decodes, PSK Reporter and WSPR data,
  noise readings. Adding a retention rule needs the operator's OK.
- CHIRP export (an HT's programming) writes Duplex off for every channel outside the US amateur bands, or whose transmit
  frequency is (ADIF's 8M, 5M and 4M are not US bands: 40 to 45 MHz is public safety), so a radio that would key anywhere
  cannot key on police, air, rail, marine or GMRS channels. NFM stays NFM (12.5 kHz channels), it is not folded into FM.
- A rig's `coverage` (receive ranges in MHz) filters the Scanner and "Add all in group"; empty means not known, nothing is
  filtered. A frequency or mode the rig refuses during a scan locks that channel out instead of ending the scan.
- Archive stations never upload and the API refuses new QSOs for them; imports and LoTW downloads may still fill them.
- Merging never crosses stations: `findMatch` only looks at rows of the station `assignStation` picks. LoTW copies
  match by mode group within 30 minutes; two local logs must share the mode or be within 2 minutes.
- Station assignment reads only `fields`, never `defaults`, so `reassign` (run on every `serve` start) can move a
  QSO when `stations.yaml` changes, and re-derives `new` / `not_for_upload` from the station's flags.
- ADIF lengths are bytes; `parseAdif` works on a Buffer and `writeAdif` writes byte lengths.
- Uploads only send QSOs inside the active certificate's QSO dates (TQSL `-a compliant` would skip the rest and
  still exit 9). `w1giv requeue` puts uploaded-but-never-seen QSOs back in the queue.
- Sync, pull, upload and the service syncs hold a lock row in `state` (`lock.<name>`, `src/locks.ts`, `rust/crates/server/src/locks.rs`),
  shared by CLI and both servers. The holder renews `beat` every 20 s; a beat 2 minutes old is dead. Never judge a lock by
  process number or host name (they mean nothing across containers). A row without `beat` (1.14.5 or older) is held 2 h.
  A beat does not protect a holder that was paused: every request that changes something elsewhere first checks that the
  row still has this run's id (`mustOwn`, `Svc::own`), and marks go only onto rows still as they were read. A LoTW POST
  that got no answer is kept in state `lotw.unanswered`: those QSOs wait an hour and for a later download. Waiting is no
  failure (ok, monitor up); a retry is set for when the hour ends. A time over 2 minutes ahead becomes now. A run that
  lost its lock writes no `sync.last`, heartbeat or retry. A run nobody asked for (retry, inbox,
  certificate, catch-up retry) posts an unanswered contact again at most twice between nightly runs (state `lotw.resent`,
  `W1GIV_UNANSWERED_WAIT_MS` shortens the hour in tests); a sync by hand and the nightly run always may. Only the first nightly run
  of a slot (`lotw.resent.slot`) is one: a later catch-up of the same slot counts as automatic. A refused repeat leaves
  the earlier POST's time and count. Rust reads a write body over 1 MiB into bounded room, at 30
  KiB/s or faster after 60 s, works on one large one at a time, and on SIGTERM finishes writes whose body is in.
- The image holds both servers: `W1GIV_SERVER=rust` makes `w1giv-server supervise` the first process (Rust on the port,
  TypeScript behind it, a fresh token each start; `rust/SWITCH.md`), unset runs TypeScript alone. The Leptos pages are
  built in the image into `web/next` (never `web/dist`). `scripts/image-smoke.sh <image>` tries both ways.
- `W1GIV_RUST_OWNS` (comma list: `sync`, `services`, `solar`, `sats`, `lookup`, `psk`, `spots`; `src/owns.ts`, `rust/crates/server/src/owns.rs`): a unit the Rust server owns is not started
  here. `sync` = the LoTW sync (pull, upload, confirm pull, stuck check), the nightly schedule with `missedSync` and `sync.retry`,
  and the certificate inbox watcher (Rust: `rust/crates/server/src/lotw/`). What follows LoTW in the nightly run (QRZ, Club Log,
  HamQTH, WRL) still runs here, called by Rust at `POST /api/internal/sync-rest`; `kickUploads` here goes to Rust's
  `/api/internal/kick-uploads`, which passes it back to `/api/internal/kick-uploads` here (that route starts the timers locally, so
  nothing loops). Both need `W1GIV_INTERNAL_TOKEN` (loopback only) and `W1GIV_RUST_URL`; a server refuses to start when the
  other answers with a different list (`GET /api/internal/owns`). After its start nothing about the lists stops the Rust
  server (it is the front door; Halt goes through it): a different list seen twice holds back new work of the units that differ (`services` with `sync`) until they agree,
  anything else is asked again. Each side shows what is wrong in `/api/health` (feed `units`; Rust leaves it in state `owns.rust`).
  The TypeScript server says its own verdict in the same answer (`problem`), which Rust's health shows beside its own; two
  asks in a row without an answer alert there too. `W1GIV_CONFIRM_DELAY_MS` shortens the 60 s wait before the confirm pull (tests).
  `services` (only with `sync`; Rust: `rust/crates/server/src/services/`) = the QRZ, Club Log, HamQTH and WRL syncs, their 30 s kick
  timers and `POST /api/{qrz,clublog,hamqth,wrl}/sync`; Rust then runs them in its nightly run itself instead of calling `sync-rest`,
  and this server never starts its own timers. Tests shorten them with `W1GIV_SERVICE_GAP_MS` (pause between requests) and
  `W1GIV_KICK_DELAY_MS` (`src/gap.ts`).
  `lookup` (Rust: `providers.rs`) = the QRZ XML session: Rust asks QRZ, and `lookupCall` here asks through
  `POST /api/internal/qrz-lookup` (never itself, so one session). Without it a lookup that needs QRZ is forwarded here; Rust
  asks callook either way. Tests point both at stand-ins with `W1GIV_QRZ_XML_URL`, `W1GIV_CALLOOK_URL`. `PUT /api/settings`,
  `/api/setup/operator` and the profile writes stay here (this process holds the environment and the station list); Rust
  never writes `settings.json` or `secret.key`.
  `psk` (Rust: `rust/crates/server/src/psk.rs`) = the PSK Reporter polling and live feed, and `/api/psk`; this server then only adds
  the columns an older log lacks. Tests point both at stand-ins with `W1GIV_PSK_URL`, `W1GIV_PSK_MQTT`, `W1GIV_PSK_FIRST_MS`,
  `W1GIV_PSK_EVERY_MS`.
  `spots` (Rust: `rust/crates/server/src/spots.rs`, rules in `rust/crates/core/src/spots.rs`, routes `routes/spots.rs`; off by
  default) = the DX cluster and RBN logins, the POTA poll, the spot buffer, `/api/spots` (`/status`, `/bands`, `/heard`,
  `/self`), the live station's `/api/awards/detail`, the contest band map and `perf_rbn`. This server then opens none of the
  three connections (two logins with one call throw each other off) and copies buffer, status and "who hears me" from
  `GET /api/internal/spots` every 3 s (`followRust`) for WSJT-X decodes (POTA activators) and `/api/health`; nothing waits for
  it, and while it does not answer the copy ages out and every feed shows as not connected. A GET the Rust server cannot answer
  exactly is forwarded and answered from that copy. A spot of our own signal is written once to the connection logged in then,
  never queued or repeated; its 15 minutes are stamped before it goes out and put back only when the line never left this
  server (not when the cluster's answer reads like a refusal or the connection closes; if the put-back cannot be written
  the stamp stays). Two 401/403/404 answers to `/api/internal/owns` (non-answers in between do not reset the count) hold every unit of the
  Rust server back until a list agrees (that server may have lost its list too): the spot logins close, no sync starts. Tests point the
  three at fakes with `W1GIV_DXCLUSTER`, `W1GIV_RBN_ADDR`, `W1GIV_POTA_URL` and shorten the times with
  `W1GIV_POTA_EVERY_MS` and `W1GIV_SPOTS_{POLL,BACKOFF,PROMPT,IDLE,SILENT,PRUNE,MARKS,RETRY,ANSWER,REFUSAL,SEND_AFTER}_MS`;
  parsers fuzzed against the TypeScript in `tests/spots_fuzz.rs` (`W1GIV_FUZZ_N`).
  `solar` (Rust: `rust/crates/server/src/solar.rs`) = the N0NBH fetch loop and `/api/solar`; Rust keeps its last error in `state` key
  `solar.error`, which `/api/health` here reads with `solar_cache`. Tests point both at a fake feed with `W1GIV_SOLAR_URL`,
  `W1GIV_SOLAR_EVERY_MS`, `W1GIV_SOLAR_RETRY_MS`. The contest calendar needs no unit (its only state is a cache, one per server):
  `W1GIV_CONTESTS_URL`, `W1GIV_CONTESTS_CACHE_MS`. The nets reads and `/api/lookup/:call` (cache and license build only) are native
  without a unit; anything that needs QRZ or callook goes to this server.
  `sats` (Rust: `rust/crates/server/src/sats.rs`, maths in `rust/crates/core/src/sats*`) = the CelesTrak and SatNOGS fetch loop and
  the computed passes: `/api/sats/passes`, `/passes/track`, `/next` and the passes of the nets calendar. Without it those stay
  here (the kept passes set the sampling grid, so AOS and LOS can differ by a second). `/api/sats`, `/api/sats/:norad/doppler`
  and `/api/reminders*` are native in Rust either way. Doppler tracking and SSTV stay here and notice new elements by the stamps
  in `sats_meta` (`noticeData`). Rust's SGP4 gives satellite.js' digits bit for bit (`crates/server/tests/sats_sgp4.rs`; run it
  again when satellite.js or Node changes). Tests: `SATS_TLE_URL`, `SATS_TX_URL`, `W1GIV_SATS_EVERY_MS`,
  `W1GIV_SATS_TLE_EVERY_MS`, `W1GIV_SATS_TX_EVERY_MS`, `W1GIV_SATS_RETRY_MS`.
- `W1GIV_SERVER=rust-only` (`w1giv-server serve`, `rust/crates/server/src/alone/`): the Rust server with nothing behind
  it, never the default. A new TypeScript route, table or column, timer or outside fetch needs its Rust side there too:
  regenerate `alone/schema.json` (`tsx scripts/rust-schema.ts`, checked by `test/rust-schema.test.ts`), and keep PLAN.md's
  "Rust alone" tables true. With `rust` the file writes stay TypeScript's: two writers must never exist.
- The Digital page's advice in Rust (`rust/crates/server/src/digital/`, sums in `rust/crates/core/src/digital/`; part of
  the unit `radio`, no unit of its own). Native now: `GET /api/digital/messages`, `GET /api/wsjtx/pending`,
  `POST /api/wsjtx/pending/retry` and `/log`, and with the hub `GET /api/digital/advice`, `/review`, `POST /api/digital/log` and the
  pending DELETE. Nothing in it starts by itself:
  the hub calls `advice::settle_now` (every 60 s), `advice::log_finished` (every 10 s), `record::tick` (about once a
  second) and `record::flush` when it stops, and hands in what it knows as `view::View`. A change to
  `src/features/digital/`, `unlogged.ts`, the pending QSOs or the writers of `perf.ts` changes the Rust too
  (`tests/digital_*.rs` compare them; speed: `digital_speed.rs`, `--release -- --ignored`).
  `radio` (Rust: `rust/crates/server/src/radio/`, off by default, reviewed but never run on a real radio) = everything that
  reaches a radio, the WSJT-X link, SSTV (`radio/sstv*.rs`, codec `core/src/sstv/`) and the station app's routes
  (`radio/station.rs`; tokens stored as the TypeScript stores them, so an app stays paired either way). With it this server opens no rigctld
  connection (`RigctldClient.connect` refuses) and no WSJT-X socket, and starts no scan, watcher or tune. Rust keeps the
  routes even while the lists differ (unkey and Halt), starts nothing that transmits then, and refuses anything that
  transmits without `operator.ack` or with the radio known to be off. What the WSJT-X side knows comes through the
  `Hub` trait (`radio/mod.rs`), which the hub is (`radio/hub*.rs`: one thread for events, one each for the log, the advice's
  clocks, the radio, and the Halt repeats with the SWR guard; state under one lock held for sums; Halt counts itself before any lock). Radio routes run on their own threads, a halt bumps `Gate` and a
  keying command is written under its lock, unkeying uses a fresh connection and is read back (`unkey_confirmed`).
  `tests/radio_rigs.rs` drives both servers against a fake rigctld (`tests/support/fake_rig.rs`) and compares every
  command; `W1GIV_RADIO_DIFF=<file>` writes what differs. Where Rust differs on purpose: PTT is read back after every
  unkey, memory jobs and tracking wait for receive before reading the VFO (that switches it), a scan or Doppler run is put back only once the radio says it receives, a tune sweep stops when an unkey is not
  confirmed, and a tuner with no answer or unreadable PTT is switched off and unkeyed.
- The scheduler only arms the next `SYNC_AT`, so `serve` catches up at start (`missedSync` in server.ts): no `sync.last` started since the last slot = the nightly run (with QRZ) 2 minutes later; else a `sync.retry` left by the old process runs at its time.
- The key passphrase goes to `tqsl-crq` in its environment (`TQSL_KEY_PASSWORD`, and `P12_PASSWORD`), never on the
  command line; the same user and root can still read a running process's environment.
- Outgoing requests go through `src/net.ts` and `rust/crates/server/src/http.rs` (redirect rules; `secretFetch` /
  `secret_client` for a request with a key), and every answer is read there with a size limit. A source test in each
  keeps it so. A new TLE field or fixture needs a right checksum and an epoch within 400 days of the app's clock.
- Calling CQ again needs a person at a page: `pageAt` is set only by `POST /api/wsjtx/watching` (a GET never counts), which the web app sends
  while the page is visible and used in the last 10 minutes; after 150 s without it the run ends and a CQ already
  enabled is halted (legal audit 2026-12-16, 97.109/97.221).
- A UDP sender proves nothing: anything on an allowed address can say it is WSJT-X. So Halt goes to every sender heard in
  the last 10 minutes (`heard`), whatever a goodbye or a new instance says; with two addresses nothing is pressed, tuned or
  reported (`crowded`) unless each is named by itself in `W1GIV_WSJTX_ALLOW`; the radio's own dial decides whether a band
  change is real; contacts and decodes are capped. A late answer is replied to only when `attended`.
- What only the station app sends (`HELPER_PATHS`) needs its token once a computer is paired.
- Every outside request goes through `src/net.ts` or `http.rs` (redirect rules, a size limit counted unpacked); a test in each
  server refuses any other way of reading an answer.
- A repeater shift (DUP) left on the radio applies in data modes too as far as the IC-7100 manual tells (its [DUP] key
  has no mode limit; TONE is FM only), so wsjtx.ts `watchShift` reads it while Enable Tx is on and clears it, and a
  tune to any mode but FM clears it first (setRig).
- Hamlib 4.7.1's `set_bank` sends the bank as two BCD bytes (`08 A0 00 0n`, icom.c `BANK_NB_LEN 2`); the IC-7100
  manual's table has one (`08 A0 0n`). `tuneMemory` sends the bank raw and checks for FB; `V MEM` and `set_mem` match.
- Headless WSJT-X (Qt 5.15) joins AT-SPI only with `QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1`, the `AT_SPI_BUS` root property
  set on the display before it starts, and `Xvfb -noreset` (without it the server resets when the last client leaves
  and the property is gone). `station/linux/entrypoint.sh`.
- WSJT-X 3.0.2 links Hamlib 4.7.1 (commit d042479) statically and its source tarball lacks Hamlib: both are kept on the
  `sources-wsjtx-3.0.2` release (GPL). A new WSJT-X version means a new sources release (`scripts/release-sources.sh`).

## The features page

`docs/features.md` (w1giv.com/features/, linked from the home page and first in the menu) lists everything W1GIV does,
as bullets (the owner, 2026-12-16: "ALL new features have to update this", for search engines and AI assistants).
Every new or changed feature updates it in the same pull request; CI's changeset job refuses a minor or major changeset
without it. Concrete words (protocols, services, formats, limits), only what the code does, invented data only.

## Memory terms

Use these words on the pages, in the API and in notes (the owner, 2026-12-16): **Entry** (one library frequency, all its
fields); **Category** (how the library is sorted; the API field `group` stays as its alias); **Channel** (a numbered
memory place in a radio); **Bank** (a fixed block of channels the radio numbers itself, IC-7100 A-E x 99 so 23 shows
as A23; the profile keeps the maker's word in `bankWord`; `bankInLabel: false` for a radio that only steps through its
banks and shows the plain number, `numberFrom: 0` when it counts from 0, like the IC-R7100's 000-899); **Virtual Bank**
(a named run of channels on one radio kept by W1GIV, `src/features/rigs/vbanks.ts`: the same name on several radios
is kept in the same order (a Heard or Worked mark never moves an entry), new entries at the end, 2 free channels per bank after a layout, an
unverified entry the only one ever taken out to make room); **Scan list** (sets a channel is tagged into, several per
channel); **Channel name** (the short name the radio shows); **Profile** (what a radio's memories hold); **Channel
settings** (per-radio options on one channel, from the lists in its profile). A frequency or mode a radio cannot hold
is refused; what only transmitting needs (a tone it lacks, split, a longer offset, outside its transmit ranges) keeps
the channel receive only on that radio.

## Web app rules

- The UI follows the owner's design canvas screen for screen (layout, sizes, colours, copy). Shared classes live in
  `web/src/styles.css`; per-screen styles stay inline in that screen.
- Controls and panels come from Stylesheet 2 (gemivnet/stylesheet): its `ss-` classes and tokens, `data-accent="azure"`
  and `data-density="compact"`, light or dark following the device. No hero. Cards and buttons have no border: what
  must stand out gets an inset ring (`box-shadow: inset ...`), never `border-color`. No hex colors in the UI: add a `light-dark()` variable in
  `styles.css` for data colors the tokens do not cover. Canvas drawings (the SSTV picture) keep their own.
  In the Leptos pages a part that is only a class is written as that class (`ss-btn`, `ss-btn-xs`, `ss-input-sm`,
  `ss-well`, `ss-tag`); a part with markup of its own is in `rust/crates/web/src/components/ss/` (`Field`, `Progress`,
  `Dot`). A component's children are built untracked, so read signals inside closures there.
- Real data wherever the backend has it. A panel without a backend shows invented data from `web/src/mock/` (each
  file starts with the `═══ MOCK DATA ═══` banner) and the `<Mock />` chip, never invented numbers passed off as
  real. `web/src/sources.ts` lists every panel of every screen as `real` (with its API) or `mock` (with what it
  waits for); `test/sources.test.ts` fails when the code and the list disagree. When a backend lands: wire the
  panel, delete the mock data, drop the chip, update sources.ts. Reference data (band plan) is not mock.
- Owner-specific data (his area's net sheets, his radios, his gear) lives in env or the database, never in code.
  Mock, fixture and demo data are invented: no real grid, address, name or real person's callsign record.
- Honest empty states ("No spots yet", "Set the Pi address"), not placeholders.
- No em dashes and no exclamation marks in UI copy.

## Work

`yarn test`, `yarn typecheck`, `yarn screenshots`. Changing what the CLI prints changes the screenshots: run it.
A new file in `rust/crates/server/tests` goes into one group in `rust/ci-tests.sh` (`rust/ci-tests.sh check`, run by
the `quality` check, fails otherwise). The image layer cache is written only by runs on main, never by a pull request.
Deploying an image with an unchanged tag: remove the old container before redeploying, or compose keeps it.

- Club Log REST API (clublog.org/api/v1, read 2026-12-16 from the support knowledge base; the OpenAPI page needs a login):
  60 requests a minute, 500 general a UTC day, 10,000 QSO uploads a day. `/qso/batch` answers `{ results: [{ status:
  created|updated|duplicate|rejected, qsoid, message, warning }] }`, one per QSO in the order sent (seen on a probe of two). Bands it takes: 160 to 2 m, 70, 23, 13 cm
  (no 220 MHz, 33 cm or 2200/630 m: those are refused and kept as errors). The legacy realtime.php/putlogs.php API is
  closed to new projects.
- QRZ Logbook API (logbook.qrz.com/api, form POST KEY/ACTION/ADIF/OPTION, URL-encoded replies, ADIF HTML-escaped in
  FETCH): QRZ's doc page refuses automated fetches; the protocol was confirmed from the Wavelog and KLog clients.
  STATION_CALLSIGN must be the book's own call (from STATUS), or QRZ answers "wrong station_callsign".
