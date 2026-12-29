# Switching a server over to the Rust front door

For the operator. The image holds both programs. With today's settings it runs the TypeScript server alone, exactly as
before. Two settings in `.env` change that (step 9 below is a third way, with no TypeScript server):

```
W1GIV_SERVER=rust            # the Rust server takes the port, the TypeScript server runs behind it on loopback
W1GIV_RUST_OWNS=solar,psk    # the parts the Rust server runs itself; unset or empty: none
```

Then `docker compose up -d`. Do not set `W1GIV_INTERNAL_TOKEN` or `W1GIV_RUST_URL`: a token is made at every start and
both are handed to the two programs inside the container. `W1GIV_TS_PORT` (default 8081, inside the container only) moves
the TypeScript server if `PORT` needs that number. `HOST` must be `0.0.0.0`, `::` or a loopback address.

## Going back

At every step: take the name out of `W1GIV_RUST_OWNS`, or remove `W1GIV_SERVER` to run TypeScript alone (the image then
ignores `W1GIV_RUST_OWNS`), then `docker compose up -d`. Before going back to an image older than 1.15.3, remove both
settings: it stops at a list it cannot agree on. Both work on the same database. Nothing has to be restored or converted.
`rust/crates/server/tests/switch_back.rs` does this for every step below with the real TypeScript server and fake
services: the Rust pair adds, changes and deletes contacts and runs the unit, stops, TypeScript alone starts, shows the
same log, changes no row by starting, and writes on. It does not cover real services or a real radio.

## Before the first step

- The station is idle (below), and there is a fresh copy of the database outside the volume:
  `docker compose exec w1giv node -e "new (require('node:sqlite').DatabaseSync)('/data/w1giv.sqlite').exec(\"VACUUM INTO '/data/before-rust.sqlite'\")"`
  then `docker compose cp w1giv:/data/before-rust.sqlite .`
- Whatever stops the container gives it 20 s (`stop_grace_period: 20s`, or `docker stop -t 20`). The Rust server may
  use 16 s of it to unkey the radio and finish a save.
- One step at a time, with time in between: at least a night for anything that syncs or runs on a timer.

After every step: `/healthz` answers (now it means both programs answer), `/api/health` shows nothing new (the entry
"Which server runs what" appears only when something is wrong), the version at the bottom of the menu is the one you set,
and `docker compose logs` has no line from `w1giv-supervisor` saying a server ended.

## The order, safest first

| Step | `W1GIV_RUST_OWNS` | Look at | What could be lost |
|---|---|---|---|
| 0. front door only | empty | Every page. Add a test contact by hand, edit it, delete it. The logbook export. A Halt. | Nothing stored. The Rust server already answers many pages and writes the log itself at this step, so this is where the log's writes change program. |
| 1. solar | `solar` | Spots & Propagation: the solar numbers have a new time within an hour; `solar` in `/api/health`. | Nothing: a missed fetch is fetched again. |
| 2. PSK Reporter | `+psk` | Digital: who heard us, after a transmission or two; `/api/psk`. | Reports arriving during the restart, unless PSK Reporter still returns them on the next poll. |
| 3. spots | `+spots` | Spots: cluster, RBN and POTA connected and new spots coming; contest band map. | The spots held in memory (they fill again). |
| 4. lookup | `+lookup` | Look up a callsign that is not cached; a new decode gets its name. | The QRZ session (it logs in again). |
| 5. satellites | `+sats` | Satellites: passes and their times (AOS and LOS may differ from before by a second); `tle` and `satnogs` in `/api/health`. | Nothing: elements are stored. |
| 6. LoTW sync | `+sync` | Sync now, then the next morning the nightly run: `lotw` in `/api/health`, new QSLs, and the number uploaded is the number of new contacts. A certificate in the inbox installs. | An upload cut off by a restart waits an hour and for a later download, then is posted again. What reaches LoTW cannot be taken back, so check the first sync closely. |
| 7. log services | `+services` | QRZ, Club Log, HamQTH and World Radio League: run each, then log a contact and see it arrive; the Logbook's columns. | A kick timer running at a restart (the contact goes at the next start or night). |
| 8. the radio | `+radio` | See below. | Decodes and notices held in memory, as at any restart. |

`+name` means the list so far plus that name. `services` only works together with `sync`. The two programs must be told
the same list; a server that finds the other with a different one does not start the units that differ and says so in
`/api/health`.

## Step 8, the radio: only with the operator at the station

The radio unit has been reviewed and tested against fake radios and a fake WSJT-X. It has never run a real radio.

1. Turn auto-tune off (Tune & SWR), and note how it was. With it on, a band change keys the radio.
2. Be at the radio, able to switch it off. Use a dummy load, or an antenna you may transmit on.
3. Set the list, `docker compose up -d`, and check, in this order, each against the radio's own display:
   - Receive only: the frequency and mode shown follow the dial; decodes arrive; the station computer shows as paired
     and online (its pairing is kept, nothing is re-paired).
   - Set a frequency and a mode from the page.
   - Halt, while nothing is transmitting.
   - Tune at low power, then Halt during it: the radio returns to receive.
   - One FT8 exchange or a CQ, then Halt during a transmission.
   - SSTV receive; a send only if you mean to use it.
   - CW send and Halt, the scanner, a satellite track and a memory write, each before you rely on it.
4. Restart the container once while idle and see that the radio stays in receive and WSJT-X links again.
5. Put auto-tune back.

If anything is wrong: Halt, switch the radio off if it does not return to receive, then go back as above.

If the Rust server is killed while it is keying, nothing unkeys the radio until the container is up again (a few
seconds; the server then resumes unkeying a tune). This is one more reason the operator is there for this step.

## Step 9, the Rust server alone: only after the radio unit has proven itself

```
W1GIV_SERVER=rust-only       # one program, no Node: every part on, nothing forwarded
```

Take this step only when step 8 has run for a while with nothing wrong. It is never the default. `W1GIV_RUST_OWNS` is
ignored, and the radio's rules are those of step 8: be at the station for the first start, with auto-tune off.

What changes:

- The pages at `/` are the Rust ones; old `/next/` links still work. `W1GIV_PAGES=react` keeps the pages you know.
- The server writes `stations.yaml` (comments kept), `settings.json` and `secret.key` itself. Both other ways read them.
- Restart in Settings ends the program and docker starts it again, with the same refusals as before.
- The command line is `docker compose exec w1giv w1giv-server <command>`; `w1giv <command>` (TypeScript) still works too.
- If something this server cannot read exactly is stored or sent, it refuses that request in words and writes nothing.

The first start on a log TypeScript has not used since an upgrade does the same migrations, with the same copy in
`backups/` first. Going back is the same as at every step: set `W1GIV_SERVER=rust` with the full list, or remove it.
One thing first: this server leaves contacts where they are when a changed `stations.yaml` would take more than 25 of them
(or 5% of the log) off their station at once, and says so in its log and on the Events list. TypeScript does not hold
them back and would also take them off QRZ, so put `stations.yaml` right before going back.
`tests/switch_back.rs` does that both ways after contacts, settings and a station profile were changed by the server
alone, and `scripts/image-smoke.sh` does it with the image. Neither covers real services or a real radio.

## Is the station idle? (with the radio on the Rust server)

The pages' routes keep their addresses, so a check from outside asks the same things, and they are answered by whichever
program has the radio:

| Ask | Busy when |
|---|---|
| `GET /api/rigs/active/state` | the radio is not `offline` and any of the below |
| `GET /api/wsjtx` | an instance says `transmitting` or `txEnabled` |
| `GET /api/digital/advice` | `qso.stage` is `calling`, `answered`, `reports` or `rogers` |
| `GET /api/sstv` | `send` is there without `endedAt` |
| `GET /api/noise` | `scan.status` is `scanning` |
| `GET /api/scanner`, `GET /api/sats/track` | a scan or a track is running |
| `GET /api/rigs/active/state` | `ptt` is `true`: the radio is transmitting, whatever made it (a tune, CW, the operator) |
| database, table `state` | `tune.keyed` or `tune.keyed.more` is not empty: a tune, a sweep or the tuner is at work (`GET /api/tune` holds results only) |
| database | `perf_tx` (`MAX(end)`) or an `sstv_images` row with `dir = 'tx'` (its `at` plus 4 minutes) within 30 minutes. The Rust server writes both, as the TypeScript one did |

The Restart button in Settings refuses (with the radio on the Rust server) while WSJT-X transmits or has Enable Tx on,
while a job of the server has the radio (CW, tune, SSTV), and after a transmission in the last 30 minutes. A restart from
outside (`docker compose up -d`) checks nothing: look first.

## What the supervisor does

`w1giv-server supervise` is the container's first process. SIGTERM goes to both programs; one that has not ended after
18 s is killed. When either ends by itself (a crash, or the TypeScript server's own exit for Restart), the other is
stopped, the line `the ... server ended (...)` is logged and the container exits with a failure, so that
`restart: unless-stopped` starts it again.

## Do not

- Run a second W1GIV container against the same volume, of any version.
- Switch a unit while the radio is transmitting or a sync is running.
