# W1GIV in Rust: the migration plan

Decided 2026-12-19: W1GIV moves to Rust entirely, the station app, the server and the browser UI, until no TypeScript
is left. The station app and the web move at the same time. **Axum** serves the HTTP API, **Leptos** (client-side,
WebAssembly) draws the pages.

The one rule above all others: **operating never breaks.** Every Rust piece replaces the TypeScript one only after it
passes the same tests, and the old piece keeps running until then. Everything in the repo's `CLAUDE.md` still applies:
the public-repo rules, on-air safety, a release on every merge, the signed self-update, and keeping all data forever.

## What moves (2026-12-19)

| Part | TypeScript today | Lines |
|---|---|---|
| Server | `src/` (109 files; `src/features/` 45 modules) | ~27,700 |
| Browser UI | `web/src/` (23 screens, components, API clients) | ~16,300 |
| Station app | `station/src/`, `station/windows/host.ps1` (PowerShell with C#), `station/linux/` | ~2,900 |
| tqsllib helper | `native/tqsl-crq.cpp` (C++, stays C++ or becomes FFI) | ~240 |
| Tests | `test/` | ~15,300 |

## Layout

```
rust/
  Cargo.toml              workspace
  crates/core/            pure logic, no I/O; also compiled to WebAssembly for the UI
  crates/server/          Axum + rusqlite (bundled SQLite) + tokio: the HTTP API, schedulers, the WSJT-X UDP link
  crates/web/             Leptos client-side app (built with trunk into rust/crates/web/dist)
  crates/station/         the station app: Windows, Linux amd64 and arm64
```

- **core**: ADIF (byte lengths, Buffer-safe), QSO normalising and mode groups, the 30-minute rule, Maidenhead and
  great-circle maths, station assignment, US privileges (data and image segments), the band plan, DXCC from cty.csv,
  the SSTV codec (modes, encoder, decoder, PNG), awards counting. Each module ports its TypeScript tests first.
- **server**: one module per feature, mirroring `src/features/` (`schema`, `routes`, `start`). The database file,
  its schema and `PRAGMA user_version` stay exactly as they are, so a log moves between the two servers untouched.
  `tqsl-crq` keeps being called as a process at first; linking tqsllib directly comes after everything works.
- **web**: the same routes, `styles.css` unchanged, every screen matching the React one (and the owner's design
  canvas) screen for screen. Real data and mock rules as in `web/src/sources.ts`, which moves along.
- **station**: the same pairing, home folder, settings from the server, jobs and protocol. Windows: waveIn and waveOut,
  UI Automation, the endpoint volume and the focus guard through the `windows` crate, replacing `host.ps1` and the
  Node single executable. Linux: PulseAudio and AT-SPI as now. Updates: the same signed `SHA256SUMS`, the same pinned
  Ed25519 key, but an installer name and image tag of its own, so no TypeScript app updates itself to the Rust one
  (see "How the station app moves").

## The contracts that must not change

1. **The HTTP API**: every route, status code and JSON shape. Today's TypeScript tests define them; a contract test runs
   the same requests against both servers and compares the answers.
2. **The database**: tables, columns, triggers, `user_version`, the schema fingerprints in `src/schema.ts`.
3. **Server and station app**: the `/api/station/*`, `/api/sstv/agent*`, `/api/vna/*`, noise and update routes, so any
   app version works with any server version during the change.
4. **The WSJT-X link**: the UDP messages, the press semantics and every fact in `CLAUDE.md` about them.

## How the server moves without breaking anything

- The Rust server runs in front on the public port and passes every route it does not have yet to the TypeScript
  server on an internal port. Both open the same SQLite file (WAL, a busy timeout).
- A feature with state in memory or a loop of its own moves as one unit, and the TypeScript side turns that loop off
  (`W1GIV_RUST_OWNS=<feature,...>`), so nothing runs twice: never two schedulers, two WSJT-X listeners, two rig watchers.
- Order, safest first:
  1. **Read-only and reference**: health, status, stations, lookup, DXCC, solar, contests, Part 97, nets, the Map,
     awards, the Logbook's reads, licenses.
  2. **The log's writes and sync**: log entry, imports, LoTW, QRZ, Club Log, HamQTH, World Radio League, QSL cards,
     the inbox, the nightly scheduler.
  3. **The radio's data** (database only, nothing sent to a radio): inventory, antennas, sweeps, the memory library, CHIRP,
     virtual banks, NanoVNA scans and their analysis, satellites.
  4. **Everything that commands the radio, last and as one unit** (2026-12-21: the lease that keeps two jobs off one rig, the
     rig watchers and the WSJT-X link live in one process's memory, so a scanner in Rust beside a tune in TypeScript
     could both command the radio): rigctld, the rig watchers, manual tuning, the scanner, noise scans, writing
     memories into a radio, the VNA measurement (it asks WSJT-X whether we transmit), tune, WSJT-X, Digital advice, CQ runs, queue next, boost, receive width,
     SSTV, Doppler, privileges enforcement. Each is reviewed by a fresh Opus checker against the on-air rules, tested
     against the simulated station (`scripts/dev.ts` moves to Rust too), and switched over only with the owner watching
     and the station idle.
- When nothing is left on the TypeScript side, it is removed and W1GIV becomes 2.0.0.

## The radio unit (2026-12-22)

One unit, `radio`, off by default and never half on: with it the TypeScript server opens no rigctld connection and no
WSJT-X socket, runs no watcher, scan or tracking, and forwards nothing that commands the radio; without it the Rust
server does none of these. The switch is made only at a start of both servers, with the owner there and the station idle.
The other units may be held back while the servers run; `radio` may not: while the lists differ the Rust server goes on
unkeying and halting, starts no new transmission, and says so.

Built in two steps:

1. Side by side, nothing wired to a live start:
   - **messages** (`core/src/wsjtx/`): the UDP codec, the message rules (who is called, what opens or ends a contact, CQ
     not for us), the slot and deadline sums, the choice of a clear spot, and the rules of cqrun, queuenext and boost as
     functions of plain values. Also the PSK Reporter upload packet.
   - **rigs** (`server/src/radio/rig*.rs`): the rigctld client, the lease, the watchers, set and read (frequency, mode, PTT, shift,
     power), 60 m rules, the scanner, noise scans, Doppler, writing memories, measuring with the NanoVNA. All of it talks
     to a `Link` trait, so every test counts the exact commands a radio would get.
   - **advice** (`server/src/digital/`): what the Digital page reads from the log (awards, chance, hears, messages, power, rank,
     strip, tries, review).
2. **The hub** (`server/src/radio/hub*.rs`) on top of them: written 2026-12-22. Then SSTV, the station app's routes and the
   pages' routes. What they call: `Hub::audio_poll`, `hold_feature`, `release_feature`, `hold_reason`, `on_halt`,
   `taken`. Tests with real sockets: `tests/hub_live.rs` and `hub_radio.rs` (both servers), `hub_replay.rs` (the
   simulation's sessions), `hub_safety.rs` (the rules below, each shown to fail when broken).

Rules every part keeps, each with a test that fails without it:

- Halt and unkey never wait for the database, a lock another job holds, or a network answer that is not the radio's.
- Nothing is keyed without a person's request for that very thing; nothing is retried towards "transmit". What cannot be
  read (license class, the operator's acceptance, the radio's state, a profile) counts as no.
- `operator.ack` missing, or the radio known to be off: anything that can transmit is refused by the server.
- After any error, timeout, cancel or panic between key and unkey the unkey is sent, tried again and checked, and a radio
  that does not confirm it is reported.
- One owner of the radio at a time (the lease); a crash of its holder frees it after the unkey.
- The commands sent to the radio and to WSJT-X are the same bytes in the same order as TypeScript sends, shown by running
  both against the same fake radio and the same fake WSJT-X. Where TypeScript is wrong, it is fixed there first.

**Receiving, as the radio says it.** Hamlib answers PTT from its memory for 500 ms after it set or read it, so a
reading counts only 600 ms after the last keying command. A `T` command that got no answer may be carried out later and
put a false "0" there, so with N of them outstanding "receiving" takes N+1 readings, 600 ms apart, five at most
(`rig_vfo::own_word`). Not closed, and it cannot be: another program sending `T 0` on the same rigctld fools this the
same way.

**What the hub calls:** `radio::halt` after it has stopped WSJT-X (it starts every unkey and CW stop and does not wait);
what it returns says, with `ended`, whether a tune or CW of this server was stopped and what went wrong, which Halt's
answer reports when no WSJT-X is linked (`ended` waits for the tune's end); then `radio::unconfirmed` says whether a
carrier of this server is still not confirmed off, which that answer, also the one about a picture, has to say. "Stop auto TX" calls `radio::halt_auto_only` instead: CW and a tune go on.
Also `rig_tune_jobs::band_changed` on a band change, and `radio::keying` to know whether a job here has a radio on the
air. Called from here: `quiet`, `halt_auto`, `transmitting`, `held_reason`, `hold_tx`, `release_tx`, `note`, `status`
and `calls` (the clicks that call someone now; the hub must count them, the default of 0 protects no call).

**SSTV pictures (`radio/sstv_send.rs`), where this server does more than TypeScript:** a "done" from the station app
ends a picture without a second look only from a released app of 1.14.12 or later (older ones read PTT out of Hamlib's
memory of their own `T 0`). A picture ended here that the app was handed keeps the rig until the app says it is over,
10 s at most, reading PTT and unkeying meanwhile, so a Send, a tune or Back to FT8 right after Stop waits that long at
most. The restart note is written before the app hears of the job, or there is no job. A radio keyed for a picture
counts as a tune going on. Halt and Stop wait for neither the app nor the log.

**For the hub, found while the parts were joined:** `Boost::restored` returns Err when something is stored that cannot be
read: the radio may still be at the raised power, so show the operator a notice and go on with the default.
The license setting is a `ClassSetting` (`privileges::class_setting`): "not set" checks nothing, "cannot be read"
stops every transmission. What the hub owes the other rules is listed in `core/src/wsjtx/mod.rs`. `digital/view.rs` lists what the advice wants from the hub, and nothing in `digital/`
runs unless the hub calls it.

## How the UI moves

The Leptos app is built complete beside the React one and served at `/next/` until every screen and component is
there and matches: a screenshot of each screen from the seeded invented log (`scripts/web-screenshots.ts`) is compared
with the React one. Then `/` switches to Leptos in one release and React is deleted. Mixing two single-page apps on one
site page by page would break client-side navigation, so the switch is all at once.

## How the station app moves

Every release carries both station apps, the Rust one under names of its own (`W1GIV-Station-Rust-Setup-X.Y.Z.exe`,
image tag `X.Y.Z-rust`), so no installed TypeScript app takes it by itself. The operator moves a computer over and back
with the steps in `STATION-SWITCH.md`; on Windows both installers are the same product, so either installs over the
other. CI proves it: the Linux smoke test on both architectures, `check-install-rust.ps1` (over and back, the idle
rule), `station/linux/check-install.sh` (the same on Linux), the station app tests, and `tests/differential.rs` (both
programs, one fake server, one day). It is called station app 2.0 only after one supervised session on the air with the
owner: Enable Tx, Halt, the Tx frequency, drive level, SSTV receive. Until then both are released.

## CI and releases

- CI adds `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`, the WebAssembly build and the Windows build.
- The server image builds Rust in a multi-stage Dockerfile; `THIRD_PARTY_NOTICES.txt` gains the Rust crates.
- Releases go on as they are: a changeset per pull request, a release per merge.

## Progress

| Step | State |
|---|---|
| Plan | written 2026-12-19 |
| Rust toolchain on the build host | rustc 1.100.1, wasm32 and windows-gnu targets, trunk 0.22.2 (2026-12-19) |
| Workspace and CI | rust, rust-tests (4 groups side by side, `rust/ci-tests.sh`) and rust-windows jobs on PR #38 (held, CI only); not yet required checks |
| core | ADIF, QSO, geo, config, stations, privileges, contests, SSTV codec: 45 tests. Next: DXCC/cty resolver |
| station app | ported, and level with station/src of v1.15.4. Four Opus reviews 2026-12-20/21: all findings fixed (three were TS bugs too, fixed in v1.14.1 to v1.14.3). Released beside the TS app under its own names, with a way over and back (`STATION-SWITCH.md`). Open: never run a real radio; Windows code has run in CI only; the CI-V port opens with RTS and DTR asserted, as in TS |
| server: read-only | native and contract-proven: health, version, licenses, stations, facets, status, contests (file), qsos list/ADIF/one, Part 97. Next: DXCC resolver, awards, grids, maps, service status reads Added 2026-12-21: DXCC, awards, grids, maps, service status, solar (unit `solar`), the live contest feed, nets and calendar reads, lookups that need no network. Still TypeScript: satellite passes in the calendar, lookups that ask QRZ or callook. |
| server: log and sync | log writes native (2026-12-21): the whole write model (add, merge, assign, edit, delete, busted, restore, imports, undo), proven by a differential test (8000 ops seed 7, 4005 seed 1, 3000 seed 42: every table equal after every op) and 131 write requests byte-identical; uploads still started by TS through its internal kick route. Before it goes live: an Opus review of the write port. Next: reassign and the rest, the sync engine and scheduler under W1GIV_RUST_OWNS Opus review 2026-12-21, three rounds, all findings fixed: one write at a time inside `BEGIN IMMEDIATE`, the time zone read as Node reads it (other forms refused at start and in Settings), imports let other saves in between chunks, a panic never leaves a lock or a half-done transaction. |
| server: radio data | native 2026-12-21: antennas, sweeps, the memory library, CHIRP, virtual banks (radio inventory: reads only), NanoVNA scans and analysis, satellites and passes (unit `sats`), reminders. Two Opus rounds on the radio data: all findings fixed; unreadable stored text is never read as a default (`tests/stored_json_guard.rs`), an unreadable profile transmits nowhere. Forwarded: adding or changing a radio (it touches the watchers), VNA measuring, Doppler |
| server: the log services and the LoTW sync | native 2026-12-21/22, off until switched on: units `sync` (pull, upload, nightly schedule, inbox) and `services` (QRZ, Club Log, HamQTH, WRL). Opus review 2026-12-22, five rounds: a run that lost its lock sends nothing, an upload LoTW did not answer waits an hour and is posted again by itself at most twice before the next nightly run. The same rules are in the TypeScript server. |
| server: QSL cards, contest log, performance, PSK Reporter, lookups, settings reads | native 2026-12-22 (units `psk`, `lookup`). Reviewed: QSL and contest in about 11,000 requests without a difference. Card advice, address labels and `/api/health` native 2026-12-25; still forwarded: see "What still reaches the TypeScript server" |
| server: the front door | native 2026-12-22: a differing unit list holds back only the units that differ and never stops the server (Halt goes through it); bounded request bodies; a save already received is finished on SIGTERM |
| server: spots | native 2026-12-22 (unit `spots`): cluster, RBN, POTA, the band map, the self-spot. Two Opus rounds, all findings fixed; six faults were TypeScript's too, fixed live in v1.14.8 to v1.14.10 |
| server: everything that commands the radio (one unit) | started 2026-12-22, see "The radio unit". "rigs" written (`server/src/radio/`), reviewed once 2026-12-22 and the findings fixed. The hub, SSTV and the station app's routes are written too, and the unit `radio` (off by default) starts. The same requests give the same answers and the same rigctld and NanoVNA commands as TypeScript (`tests/radio_rigs.rs`, Doppler tracking included); the safety rules are in `tests/radio_{rigs,refusals,safety,retune}.rs`. The rules for CW, late unkeys, the noise scan's tuner and the analyzer are being added to TypeScript in a change of its own: compare again once it is merged. |
| server: radio unit, advice | ported 2026-12-22 (`server/src/digital/`): contract tests on a seeded log, a differential fuzz, speed on a million decodes. Native: messages search and the pending QSOs (list, retry, log). Advice, review and log by hand are native with the hub |
| web at `/next/` | all 25 screens ported (2026-12-21), each within about 0.1% of React in screenshots at 1440 and 390. The transmit screens (Digital with SSTV, Operate, Tune, Rigs, Memories, Scanner, Noise) sent the same requests as React for every click tried on the simulated station; never run there: Call CQ and its confirmation, the band select, the passband click, SSTV Send. Opus review of the transmit screens running Opus review of the transmit screens 2026-12-21, three rounds: all findings fixed, none left (one `RadioGate` across the radio pages; missing radio state reads as off). |
| switch UI, remove React | not started |
| remove TypeScript server, 2.0.0 | not started |

## What still reaches the TypeScript server (2026-12-25)

This is about `W1GIV_SERVER=rust`, where the TypeScript server runs behind. With every unit owned, a page or the
station app is answered by the Rust server on every route but these, and they stay forwarded there: two writers must
never exist. With `W1GIV_SERVER=rust-only` there is nothing behind, and each is answered as "Rust alone" says below.

| Route | Why it is forwarded with `rust` |
|---|---|
| `POST`, `PUT`, `DELETE /api/stations` | The Rust server writes `stations.yaml` keeping its comments, and reloads the station list, reassigns the log and rewrites TQSL's `station_data` itself. The TypeScript server holds that list in memory, so two writers would diverge. |
| `PUT /api/settings`; `POST /api/setup/operator` when the license class changes; the certificate request or upload when a passphrase has to be made or kept | The Rust server writes `settings.json` and `secret.key` (sealing as `src/settings.ts` does) and applies restart settings itself. Not while the TypeScript server runs: it holds these in its environment. |
| `POST /api/restart` | It restarts the TypeScript process. Decide how the one remaining program is supervised and restarted. |
| `POST /api/setup/certificate/upload` without the unit `sync`, or over 256 KiB | Nothing: the unit is on by then; the Rust server has to answer the 413 itself. |
| `GET /api/health` while a unit is held back, without `spots`, `solar` and `radio`, or when a query of the log fails | Nothing: there is one server. Drop the condition. |
| Web app files when `web/dist` is not under `W1GIV_APP_ROOT` | The server image holds the built web app (and the Leptos one in `web/next`, served at `/next/`). |
| Inputs and stored values this server does not read as JavaScript does (the `Forward` cases in `routes/`) | Each needs an answer of its own (a refusal, or the value read) before there is nothing behind. |
| Radio database routes on a log TypeScript has not yet migrated (`routes/rigs.rs` `ready`) | The Rust server runs the lazy migrations of `src/features/rigs`. |

## Rust alone (`W1GIV_SERVER=rust-only`, 2026-12-25)

One process, `w1giv-server serve`, every unit on, nothing forwarded. Never the default. What the routes above became:

| What | Where |
|---|---|
| `POST`, `PUT`, `DELETE /api/stations` | `alone/profiles.rs`, `alone/yaml_edit.rs`: `stations.yaml` written with its comments kept, atomically; reload, reassign, TQSL `station_data` |
| `PUT /api/settings`, license class, passphrases | `alone/settings_write.rs`, `routes/setup.rs`: sealed as `src/settings.ts` does, so either server reads it afterwards |
| `POST /api/restart` | `alone/restart.rs`: the same refusals, then the process ends and docker starts it again |
| Certificate upload limits | `routes/setup.rs` (413) |
| `GET /api/health` | `routes/health.rs`: every unit is owned, so it is always native |
| Web app files | `static_files.rs`: the Leptos pages at `/` (`/next/` too), React with `W1GIV_PAGES=react` |
| The lazy migrations, an older or newer log, an empty data folder | `alone/migrate.rs` (`alone/schema.json` is generated from TypeScript by `scripts/rust-schema.ts`) |
| A `Forward` case in a route | `alone/refuse.rs`: a route TypeScript has is refused in words with nothing written, anything else is not found |
| The command line (`src/cli.ts`) | `cli.rs`: `w1giv-server <command>`, same output and exit codes |

Every timer and outside fetch of the TypeScript server, and where Rust does it. Those in `alone/background.rs` start only
in this way; the rest belong to a unit or to the radio and run the same with `rust`.

| Timer or fetch | TypeScript | Rust |
|---|---|---|
| LoTW: nightly sync, catch-up of a missed one, retries after a failure, heartbeat to the monitor | `server.ts` | `lotw/schedule.rs`, `lotw/job.rs` |
| LoTW: certificate inbox, every 5 minutes | `server.ts` `watchInbox` | `lotw/schedule.rs` `start_inbox` |
| Upload kicks of QRZ and Club Log, and the one 60 s after a start | `qrzlog/sync.ts`, `clublog/sync.ts`, `cli.ts` | `services/job.rs`, `lib.rs` `start_owned` |
| Lock beat | `db.ts` | `locks.rs` |
| Asking the other server which units it runs | `owns.ts` | none: there is no other server |
| Solar feed (N0NBH) | `features/solar.ts` | `solar.rs` |
| CelesTrak and SatNOGS | `features/sats.ts` | `sats.rs` |
| PSK Reporter polls, live feed (MQTT), queue of heard stations | `features/psk.ts`, `digital/mqtt.ts` | `psk.rs` |
| Spotting to PSK Reporter (UDP) | `features/pskupload.ts` | `radio/hub_psk.rs`; the default at start: `alone/mod.rs` |
| DX cluster, RBN, POTA, self-spot, pruning | `features/spots.ts` | `spots.rs` |
| Country file (AD1C), first after 5 s, then every 6 h | `features/dxcc.ts` | `alone/background.rs` |
| Net directory and hamfest sheets, at start and every 30 minutes | `features/nets.ts` | `alone/background.rs` |
| Part 97 from eCFR, weekly | `features/part97.ts` | `alone/background.rs` |
| WSPR poll, 20 s then every 30 minutes | `features/perf.ts` | `alone/background.rs` |
| LoTW users list, daily (the TypeScript server fetches it while it runs) | `features/digital/lotw.ts` | `radio/hub_log.rs` |
| Heard grids for the Map page, every 5 minutes | `features/maps.ts` | `alone/background.rs` |
| Contest calendar (on request, cached 6 h) | `extras.ts` | `routes/contests.rs` |
| FCC license build (read again when `manifest.json` changes), QRZ XML, callook (on request) | `features/lookup.ts` | `routes/lookup.rs`, `providers.rs` |
| Reminders (worked out on request, no timer) | `features/reminders.ts` | `routes/reminders.rs` |
| Digital advice clocks: finished contacts (10 s), settling (60 s), decode and message buffers | `features/digital/` | `radio/hub_log.rs` and the hub's clock threads (`radio/hub_jobs.rs`) |
| Unlogged contacts retried | `features/unlogged.ts` | `radio/hub_log.rs` |
| WSJT-X link, call CQ again, queue next, name lookups, power boost, SWR guard, orphan unkey, receive width | `features/wsjtx.ts`, `boost.ts`, `rxwidth.ts` | `radio/hub*.rs` |
| Tune watchdog and a carrier left on by the last run, scanner, Doppler tracking, memory jobs, NanoVNA waits, rig polls | `features/tune.ts`, `scanner.ts`, `doppler.ts`, `rigs/`, `vna/` | `radio/rig_*.rs` |
| Noise log and scans (a scan cut short is marked at start) | `features/noise.ts` | `radio/rig_noise*.rs` |
| SSTV watchdog | `features/sstv/` | `radio/sstv*.rs` |
| Restart from Settings | `features/setup.ts` | `alone/restart.rs` |
| Worker threads for long sums, deferred writes to a busy log | `offload.ts`, `dbsafe.ts` | server worker threads and the busy timeout |

## Decided from the reviews (2026-12-21)

- The server, not only the page, refuses anything that can transmit while the operator warning is not accepted
  (`operator.ack`) or the radio is known to be off: the Opus review of the web port found the TypeScript server accepts a
  CQ free text in both cases and relies on the page alone. Built into the Rust server's radio routes when they move
  (server: transmit), with tests; the TypeScript server is not changed for it now (the owner's page enforces both).
- Every write route of the Rust server runs alone and inside one `BEGIN IMMEDIATE` from its check to its write, because
  two processes share one SQLite file during the migration.

## Radio unit follow-ups (from the reviews, 2026-12-23)

- `server/src/radio/rig_set.rs` (`note_end`, `is_old`): a CW end is only ever raised while the server runs, so after a
  clock that was ahead is set right, an entry stays warned of longer than it should (a false alarm, never a missed one;
  a restart caps it).
- `server/src/radio/rig_tune_jobs.rs` (`watch_late`): when a carrier that came on late also stops answering, the notice
  waits for the end of the watch.

## Radio unit known limits

- When no thread can be had and no WSJT-X is linked, the end of a Halt (`halt_ends`) runs on a server worker and can
  hold that worker for up to 7 s. The Halt itself is counted and Halt Tx sent before that; only the answer, and other
  requests on that worker, wait. Found by reading, not run.

## To settle before the Rust server takes over (found 2026-12-21)

- Half an emoji in a QSO (a lone surrogate from a cut): done 2026-12-25. Each half is carried in Rust as one private-use
  character (U+10D800 to U+10DFFF, `jsutil::from_js`), written back to JSON as its escape and everywhere else as U+FFFD,
  byte for byte as TypeScript (`tests/stored_text.rs`). The one difference: a character of that private range really
  typed into a QSO would be taken for half an emoji.
- Never beside a server older than the lock beat in another container: it deletes a live lock at its start.
- The server image with both programs, the order in which the units are switched on and the way back: done
  2026-12-25, see [SWITCH.md](SWITCH.md). Still open: the Rust CI jobs as required checks (a repository setting).
- THIRD_PARTY notices for the crates and the ported maths: done 2026-12-25 (`scripts/rust-notices.mjs`,
  `notices/ported.txt`); a crate without its notice stops the image build and the `rust` job.
- With `sats` owned, the page and the Doppler tracker can differ by a second on AOS and LOS.
