# W1GIV

A self-hosted, catch-all station manager for a ham radio station: operating, logging, QSLs, awards, rigs,
memories, antennas, station profiles, spots, satellites and nets, in one web app. Under it sits one log for every
QSO you have ever made, split by the station location you made it from, kept in step with ARRL's
**Logbook of The World** in both directions and served over a small HTTP API.

![Operate](docs/screenshots/web/operate.png)

| | |
|---|---|
| ![Logbook](docs/screenshots/web/logbook.png) | ![Awards](docs/screenshots/web/awards.png) |
| ![QSO detail](docs/screenshots/web/qso.png) | ![Station profiles](docs/screenshots/web/stations.png) |
| ![Contest](docs/screenshots/web/contest.png) | ![QSL cards](docs/screenshots/web/qsl.png) |

More: [digital](docs/screenshots/web/digital.png), [tune](docs/screenshots/web/tune.png), [rigs](docs/screenshots/web/rigs.png),
[memories](docs/screenshots/web/memories.png), [scanner](docs/screenshots/web/scanner.png),
[antenna lab](docs/screenshots/web/antenna-lab.png), [spots](docs/screenshots/web/spots.png),
[satellites](docs/screenshots/web/satellites.png), [nets](docs/screenshots/web/nets.png), and on a phone:
[operate](docs/screenshots/web/operate-phone.png), [logbook](docs/screenshots/web/logbook-phone.png).

*Screenshots are rendered from invented demo data by `yarn screenshots` and refreshed by CI on every push.*

## The web app

`w1giv serve` serves it at `/`. Live on real data:

- **Operate**: log a contact, recent QSOs, worked-before, callsign lookup, needed spots, solar conditions, the next
  contest, satellite pass and net, and the radio panel (live through rigctld when the active rig answers).
- **Station clock** in the sidebar (big UTC HH:MM:SS) and, while the radio transmits, its own meters under it:
  power out of the radio's maximum, SWR and ALC.
- **Digital** (WSJT-X over its UDP link, run entirely from the browser; see below).
- **Tune & SWR**: key a short low-power carrier and read SWR, forward power and ALC, at one frequency or as a sweep
  across the band with a chart; the radio's frequency, mode and power are put back afterwards.
- **Logbook** with name, location and distance (miles, from the grid) for every contact, **QSO detail** (lookup,
  QSL route, mailing address, DXCC entity), **QSL cards** (LoTW and paper), **Station profiles** (LoTW certificate
  state).
- **Awards**: DXCC, WAS (also by band and mode, FT8 on its own), WAZ, VUCC and contacts by rig, opening on the home
  station.
- **Spots & Propagation**: DX cluster, POTA, optional RBN, N0NBH solar, and **Heard by**, a map of the PSK Reporter
  stations that decoded you (azimuthal, centred on your grid, coloured by SNR) with reach per band.
- **Satellites** (CelesTrak passes, sky plot, Doppler), **Nets & Skeds** (a net directory sheet, hamfests, your own
  nets and skeds, check-ins), **Rigs**, **Memories** (CHIRP import and export) and **Antennas** (the antenna
  inventory and the NanoVNA, driven from the page: calibrate, measure, live SWR, each scan compared with earlier
  ones from the same place).
- **QRZ Logbook**: one book per station, new QSOs uploaded within a minute, confirmations pulled back.
- Radios are controlled through hamlib's `rigctld` on a small computer next to them: see [`pi/`](pi/README.md).
- **NanoVNA from the site.** A NanoVNA-H4 (DiSlord firmware) on the shack PC is driven through
  [`desktop/w1giv-vna.ps1`](desktop/w1giv-vna.ps1), which long-polls the server for jobs and opens the serial port
  only while one runs. The server does the rest: open/short/load calibration per sweep grid, chunked scans with the
  median of several reads (a broadcast spike is thrown out), SWR, return loss, impedance and Smith chart per band,
  distance to fault, the SWR at the antenna end of the coax and how much power reaches it, and what changed against
  the baseline and the previous scan from the same place (verdict OK, Watch or Changed). Transmitting is held
  while the analyser works. Scans from the older desktop NanoVNA tool come in with `scripts/vna-import.py`.

### Digital modes (WSJT-X)

WSJT-X keeps decoding and transmitting; the page does everything else.

- **Simple and Advanced views.** Simple: click a CQ and let it run. Advanced adds the passband, DT and offsets,
  every WSJT-X setting its UDP link allows (submode, T/R period, tolerance, fast mode, Rx offset, work a call,
  standard messages, free text, replay, clear, location, configuration), full status and a guide to each mode.
- **Band activity** grouped by period, newest first, with each caller's **name, location and distance**. Calls to
  you are green, DX CQs a darker green than other CQs, needed entities and grids blue, stations already worked on
  this band greyed out. **Award flags**: New DXCC, DXCC unconfirmed, New state, state unconfirmed (from LoTW).
- **Who to call next**: one line above the list names the station most worth calling, why, and whether it can hear
  you. "Hears you" comes from its own PSK Reporter reports (live over MQTT) or a close neighbor's; no evidence is
  shown as none. The page only advises: nothing is sent until you click.
- **The contact under way** on the same line: the step, tries left and what comes next. One that stalls can be picked
  back up from their latest message, or logged by hand; a try that failed says why when it is known.
- **Guards**: a click during a contact needs a second one to drop it, clicks right after rows move are ignored, and
  Halt TX cancels everything planned, on every page size.
- **Sounds and notifications**, each with its own sound, for a caller, a new station by how much it matters, a QSO
  logged and a problem.
- **Mode, band and power** from the header: the band dropdown tunes the radio to the mode's dial frequency.
  A 15-second period clock shows where the cycle is.
- **Call CQ**, and the server answers the first station that replies (WSJT-X's "Call 1st"); the exchange runs on
  WSJT-X's auto-sequencing, and after the contact it calls CQ again, until Stop CQ.
- **A few calls, then stop**: a station that does not answer gets two calls (settable), not a repeat every period
  until the watchdog.
- **More power for a repeated report**: when a station has not copied your report, the power doubles, up to 50 W, for
  the repeat and goes back when the contact ends (40 to 10 m; a checkbox turns it off).
- **SWR guard**: during every transmission the server reads the radio's SWR; it warns at 2 and halts TX at 3.
- **Confirmations** at the bottom of the screen: TX on and off, each transmission, a QSO logged.
- **Logging**: QSOs WSJT-X logs land in the right station's log with the rig and the power the radio was set to,
  then go to QRZ and LoTW.
- **Heard by**: PSK Reporter receivers on this band and mode in the last 30 minutes, median and best SNR (to see a
  power or antenna change work) and a map.
- **Clock check**: the median DT of the last period, since FT8 needs the computer's clock within a second.

| | |
|---|---|
| ![Band activity](docs/screenshots/web/digital-activity.png) | ![In QSO](docs/screenshots/web/digital-qso.png) |
| ![Heard by](docs/screenshots/web/heard-by.png) | ![Worked All States](docs/screenshots/web/awards-was.png) |

![Tune and SWR sweep](docs/screenshots/web/tune-sweep.png)

The whole page in Advanced view: [digital-advanced](docs/screenshots/web/digital-advanced.png).

Anywhere in the app: click a callsign for its panel (history, what it would add to your awards, QRZ), or press Ctrl-K
to search pages and calls. `web/src/sources.ts` lists every panel as real or mock, and a test keeps it honest.

Web code: `web/src` (React, bundled by esbuild with `yarn build:web`; `yarn dev:web` rebuilds on change).

## The backend

![w1giv status](docs/screenshots/status.svg)

![w1giv qsos](docs/screenshots/qsos.svg)

## What it does

- **Station locations stay separate.** Each QSO belongs to exactly one station profile (`stations.yaml`). The grid
  it was logged from decides; a QSO with no grid falls back to the profile's dates; one that matches nothing stays
  `unassigned` and is never uploaded. Moving house means a new profile, and the old one becomes an **archive**:
  its history stays, nothing new can be logged to it, nothing from it is uploaded.
- **Pulls everything from LoTW** (`lotwreport.adi`): every accepted QSO and every QSL, incrementally from the
  watermarks LoTW returns, with your own station details and the other station's (DXCC, zones, state, county,
  grid). A bad login or a truncated report is an error, never "no new QSOs".
- **Uploads what LoTW is missing** with ARRL's own TQSL, run headless, signing each station's QSOs with its own
  TQSL station location (written from `stations.yaml`). Then pulls again to confirm, and flags anything TQSL
  called uploaded that LoTW still doesn't show after 48 hours.
- **One log from many sources.** ADIF from any logger, WSJT-X, old eQSL or QRZ dumps, and LoTW itself merge into
  one row per contact, never across stations (LoTW's copy: same call, band and mode group within 30 minutes, the
  way LoTW matches a QSL; two local logs: same mode, or within 2 minutes). Later sources only fill fields that
  are missing. A profile's rig and antenna fill `MY_RIG` / `MY_ANTENNA` when the
  logger left them out.
- **Certificates without the GUI.** `w1giv cert request` makes the key pair and the `.tq5` request on the server
  (the key never leaves it); drop ARRL's `.tq6` in the inbox folder and it is installed, backed up as `.p12`, and
  the waiting QSOs go up within minutes.
- **Nightly sync** at `SYNC_AT` local time, with an optional push-monitor heartbeat (Uptime Kuma and friends).
- **QRZ Logbook.** One QRZ logbook per station profile, each with its own API key. After the nightly LoTW sync (or
  on demand) every QSO a linked book is missing goes up one at a time (archive profiles included, busted calls
  never), an edited QSO replaces QRZ's copy, and QRZ confirmations are pulled and matched (QRZ log id, else call,
  band, mode group and 15 minutes). They show next to LoTW and never count for awards; a QRZ record the log lacks
  is only counted. At most 1000 uploads a run, the rest the next night; a refused key stops that book.
- **Club Log.** Every QSO of every profile goes to the Club Log log of the profile's callsign through Club Log's
  REST API (batches of 100, a minute after logging and after the nightly sync), with its LoTW confirmation as
  `LOTW_QSL_RCVD` and paper cards from the QSL table. An edit sends the QSO again; a deleted or busted QSO, or an old
  copy Club Log kept as a separate contact, comes off by its qsoid. More than 25 (or 5%) gone at once are held until
  `w1giv clublog sync --allow-deletes`, in case a profile went missing. Club Log log matches show on the QSO and never
  count for awards. A refused token stops automatic runs until it changes; a 429 waits for its Retry-After.

## Run it

```sh
docker build -t w1giv .
mkdir -p data && cp stations.example.yaml data/stations.yaml   # then edit it
docker run -d --name w1giv -p 127.0.0.1:8080:8080 -v "$PWD/data:/data" \
  -e LOTW_USERNAME=N0CALL -e LOTW_PASSWORD=... -e TQSL_KEY_PASSWORD=... \
  -e TZ=America/New_York w1giv
docker exec w1giv w1giv sync --no-upload      # first full download
docker exec w1giv w1giv import /data/old-log.adi
docker exec w1giv w1giv status
```

The web app and API have no login: publish them on localhost or a private network only.

| Variable | |
|---|---|
| `LOTW_USERNAME`, `LOTW_PASSWORD` | your LoTW website login (download) |
| `TQSL_KEY_PASSWORD` | passphrase of the TQSL private key (upload, certificate request) |
| `P12_PASSWORD` | passphrase for the automatic `.p12` backup after a certificate is installed |
| `W1GIV_INBOX` | folder watched for `.tq6` / `.p12` files (mount it read-only) |
| `SYNC_AT` | nightly sync time, `HH:MM` in `TZ` (default `03:30`). A server that was down at that time runs the missed sync two minutes after it starts, and a retry it was waiting on at its own time |
| `KUMA_PUSH_URL` | push-monitor URL, called with `status=up/down` after each sync |
| `QRZ_LOGBOOKS` | QRZ Logbook API keys, one per station profile: `home=XXXX-XXXX-XXXX-XXXX,field=YYYY-...` (comma list of `stationId=APIKEY`). A profile without one is not linked. Keys are never logged or served, the API shows only the last four characters |
| `CLUBLOG_TOKEN` | Club Log REST API token (`cl_...`, Settings, API tab on Club Log). Never logged or served; the API shows only the last four characters. Unset: Club Log is off |
| `W1GIV_DATA` | data directory (default `/data` in the image): `w1giv.sqlite`, `stations.yaml`, `tqsl/` |
| `SATS_TLE_URL` | satellite elements, TLE format (default: CelesTrak's amateur group), fetched at most every 12 h |
| `SATS_ACTIVE` | comma-separated satellite names treated as active (default: a curated list of working voice and FM birds) |
| `SATS_TX_URL` | satellite transmitters JSON (default: the SatNOGS DB), fetched daily; `off` skips it |
| `W1GIV_DXCLUSTER` | DX cluster for live spots, `host:port` (default `dxc.ve7cc.net:23`), logged in with the first live station's callsign; `off` disables it |
| `W1GIV_RBN` | `1` adds the Reverse Beacon Network (`telnet.reversebeacon.net:7000`): skimmer spots heard within 2000 km, and who hears the station |
| `W1GIV_POTA` | `0` stops polling POTA activator spots (`api.pota.app`, every 90 s) |
| `W1GIV_LICENSES_DIR` | callsign lookup: a local FCC amateur license build (`manifest.json` + sharded `.json.gz`), read from disk, mount read-only |
| `QRZ_USERNAME`, `QRZ_PASSWORD` | callsign lookup through QRZ XML (needs a QRZ XML subscription); unused when unset |
| `W1GIV_CALLOOK` | `off` stops callook.info lookups (otherwise used for US calls the local license build does not have) |
| `W1GIV_CTY_URL` | DXCC country file (default AD1C's `https://www.country-files.com/cty/cty.csv`), checked weekly; `off` keeps the built-in copy |
| `W1GIV_NET_DIRECTORY_CSV` | a net directory sheet in CAND format, as a CSV URL (a published Google Sheet's `export?format=csv` link) or a file path: Day, Time, Name, Sponsor, Location, Type, Freq, Offset, PL, links; fetched at most daily, the last good copy is kept when a fetch fails |
| `W1GIV_HAMFEST_CSV` | a hamfest list sheet in the same family (State, Date, Time, Name, Location, Address, Price, Website, Comment), CSV URL or file path, fetched at most daily |
| `RIGS_POLL_MS` | how often a watched rig is read through rigctld (default `1000`, minimum 250) |
| `RIGS_TIMEOUT_MS` | rigctld connect and reply timeout (default `1500`); a rig that does not answer shows as offline and is retried every 5 s |
| `RIGS_WSPR_CALL` | callsign whose WSPR spots count in Antenna Lab A/B tests (default: the first live station's callsign) |
| `RIGS_WSPR_URL` | wspr.live ClickHouse endpoint (default `https://db1.wspr.live/`) |
| `W1GIV_DIRECTORY_TZ` | time zone the two sheets are written in (default `America/Chicago`); your own nets and the calendar use `TZ` (same default) |

### A new LoTW certificate

```sh
docker exec -e CRQ_CALL=N0CALL -e CRQ_NAME="..." -e CRQ_ADDR1="..." -e CRQ_CITY=... -e CRQ_STATE=.. \
  -e CRQ_ZIP=..... -e CRQ_EMAIL=you@example.com -e CRQ_NOT_BEFORE=2015-01-01 w1giv w1giv cert request /data/N0CALL.tq5
```

Upload the `.tq5` on the LoTW website (or let ARRL's instructions guide you), then put the `.tq6` they email
back into the inbox folder.

## API

There is no login, so every request that changes something (POST, PUT, DELETE) must carry the header
`X-W1GIV: 1`. The web app adds it; for curl, add `-H 'X-W1GIV: 1'`. Another web page cannot send that header
without a CORS preflight, which the server never answers, so a page open in the same browser cannot key the
radio or write the log. Requests from a foreign `Origin` are refused too, and `W1GIV_HOSTS` (comma list) pins the
`Host` header against DNS rebinding.

| | |
|---|---|
| `GET /healthz` | liveness |
| `GET /api/status` | per-station counts, certificate state, watermarks, last sync, recent events |
| `GET /api/stations` | station profiles |
| `GET /api/qsos` | QSOs as JSON, newest first: `?station= &since= &until= &call= &lotw= &qrz= &q= &band= &mode= &confirmed= &archive=false &sort=qsl &limit= &offset=`; total in `X-Total-Count`. Each QSO has `lotw` and `qrz` (`status`, `linked`, `logid`, `uploadedAt`, `confirmedOn`, `error`); `?qrz=` only lists stations with a QRZ logbook |
| `GET /api/facets` | bands and modes in the log |
| `GET /api/awards` | DXCC, WAS, WAZ, VUCC (6 m and up) and contacts per rig (`?station= &via=lotw\|qrz\|both`); the entity is the QSO's DXCC field, else the call through the cty resolver; confirmed = LoTW unless `via` says otherwise |
| `GET /api/awards/detail`, `GET /api/awards/missing` | the contacts and live spots behind one state, entity, zone or grid; the entities and states not worked yet |
| `GET /api/dxcc/:call` | DXCC entity, CQ/ITU zones, continent for a call (cty.csv: exact calls, prefixes, /P /M /MM, VP2E/W1AW, call areas, zone overrides); `GET /api/dxcc` says which file is in use |
| `GET /api/lookup/:call` | who holds a call: QRZ, local FCC license data, callook.info, cty, merged with each field's source in `from`; cached 30 days (not found 3 days), `?refresh=1` skips the cache |
| `GET /api/contests` | the WA7BNM contest calendar, next 8 days, cached 6 h |
| `GET /api/contest/match` | the rules that fit a contest on the calendar |
| `GET /api/qsos.adi` | the same, as ADIF |
| `GET /api/qsos/:id` | one QSO with every ADIF field |
| `POST /api/qsos` | log QSOs: JSON (an object or array of ADIF fields) or an ADIF body. Refused whole (422) if any QSO would land on an archive or on no station |
| `POST /api/sync` | run the LoTW sync now (`?upload=false` to only pull) |
| `GET /api/qrz` | QRZ Logbook per station profile: `linked`, `keyHint` (last four characters), counts (`new` to upload, `uploaded`, `confirmed`, `error`, `skip`), the book's call and size from QRZ, the pull watermark, the last run and its error; `running` |
| `POST /api/qrz/sync` | run the QRZ Logbook sync now (`?station=` one book, `?retry=errors` sends refused QSOs again): the result, or 202 `{ running: true }` when it takes longer than 20 s (poll `GET /api/qrz`); 409 while one runs |
| `GET /api/clublog` | Club Log: `linked`, `tokenHint`, the callsigns, counts (`uploaded`, `waiting`, `error`, `matched`), deletes still to send, `holdUntil` (a 429), `tokenRefused`, the last run; `running`. `GET /api/qsos/:id` carries the QSO's `clublog` state |
| `POST /api/clublog/sync` | run the Club Log sync now (`?retry=errors` sends refused QSOs again): the result, or 202 `{ running: true }` after 20 s; 409 while one runs |
| `GET /api/sats` | tracked amateur satellites: elements epoch, kind (FM, linear, other), main uplink and downlink from SatNOGS |
| `GET /api/sats/passes` | passes over the first non-archive station's grid: `?hours=24 &minEl=0 &norad=`; AOS, LOS, peak, azimuths and an az/el/range-rate track every 15 s; `track=0` leaves the path out, `active=1` and `kinds=` narrow the list |
| `GET /api/sats/next`, `GET /api/sats/passes/track` | the next pass; the path of one pass |
| `GET /api/sats/:norad/doppler` | live az/el, range rate and Doppler-corrected uplink and downlink (`?at=` ISO time) |
| `GET /api/digital/advice`, `/messages`, `/review`, `POST /api/digital/log` | advice for the Digital page (who probably hears you, the best next call, the QSO in progress, bands, odds); saved decodes; needed stations missed; log the QSO in progress by hand. Nothing here transmits |
| `GET /api/spots` | live spots, newest first: `?band=20M,40M &mode=CW &source=cluster,pota,rbn &needed=true &limit=200`; each marked `needed` (`entity`, `call`, `band` or null) against the log |
| `GET /api/spots/status` | per source: enabled, connected, last spot, last error |
| `GET /api/spots/bands` | spot count per band in the buffer (`?source=`) |
| `GET /api/spots/heard` | RBN skimmers that heard the live station in the last 30 min, per band |
| `GET /api/solar` | N0NBH solar data (SFI, A, K, X-ray, sunspots, HF band conditions day/night, VHF phenomena), fetched hourly; 503 until the first fetch |
| `GET /api/nets/calendar` | occurrences of followed directory nets, your nets and skeds, hamfests and contests: `?from=YYYY-MM-DD &to=` (default: this week; `?view=month`); dates and times in `TZ`, check-in stats per net |
| `GET /api/nets/next` | the next followed nets and skeds from now (`?limit=3`), 14 days ahead |
| `GET /api/nets/directory` | the whole net directory: `?q= &day=mon..sun &band=2m`; recurrence it could not read is `flagged` |
| `POST`/`DELETE /api/nets/directory/:key/follow` | put a directory net on your calendar, or take it off |
| `GET`/`POST /api/nets/mine`, `PUT`/`DELETE /api/nets/mine/:id` | your own nets and skeds: `kind` (net, sked), `name`, `freq`, `mode`, `tone`, `recurrence` (the directory's vocabulary: "Tuesday", "Weekdays", "1st & 3rd Sunday", "Dec 26", or a date), `time`, `ncs`, `reminderMin`, `notes`, `status`, `following` |
| `GET`/`POST /api/nets/checkins` | check in to a net occurrence (`source`, `ref`, `occurrence`); posting `heard` again for the same occurrence stores the stations heard with it |
| `GET /api/hamfests` | the hamfest list (`?upcoming=1`), dates parsed, cancelled ones marked |
| `GET /api/reminders` | nets, skeds and satellite passes with a reminder, starting in the next `?hours=36`: `at`, `leadMin`, `title`, `detail`, `link`. The web app turns them into browser notifications while a tab is open |
| `GET /api/contest/defs`, `GET /api/contest/suggest` | contest rules (Field Day, Winter Field Day, Sweepstakes, ARRL 10 m, ARRL DX, CQ WW, CQ WPX, NAQP, ARRL and CQ VHF, state QSO parties, IARU HF, CWT, generic): exchange fields, dupe rule, multipliers; the major contests on now or within a day with the rules that fit |
| `GET`/`POST /api/contest/sessions`, `GET`/`PUT`/`DELETE /api/contest/sessions/:id` | contest entries: `def`, `title`, `sent` (your exchange), `category` (Cabrillo categories), `end`. GET returns the scored log (dupes, points, multipliers, newest first), score, rates, QSOs per hour and the multipliers still needed |
| `POST /api/contest/sessions/:id/qsos`, `PUT`/`DELETE …/qsos/:qid` | log, fix or delete a contest QSO (`call`, `freq` kHz or `band`, `mode`, `rcvd`); each also goes into the main log with `CONTEST_ID`, `STX`/`SRX` and the exchange fields; a fix or delete follows into the main log while the QSO has not been uploaded |
| `GET /api/contest/sessions/:id/check`, `…/bandmap`, `…/cabrillo` | before logging: dupe, new multipliers, call history and zone prefill (`?call= &band= &mode=`); live spots on a band marked Dupe, Mult or New; the Cabrillo 3.0 file |
| `POST /api/rigs/:id/morse` | key CW through the radio's keyer (`{ text }`, hamlib send_morse), `{ stop: true }` stops it |
| `GET /api/qsl/summary`, `GET /api/qsl/cards?tab=send\|await\|recv`, `GET /api/qsl/suggest` | paper cards: counts and postage, the queue to send, cards awaiting a reply, cards received; entities worked but confirmed neither on LoTW nor by a card |
| `POST /api/qsl/cards`, `PUT`/`DELETE /api/qsl/cards/:id`, `POST /api/qsl/cards/sent` | queue a card for a QSO (`qsoId`, `route` direct, bureau or manager, `via`, `reason`), change it (`sent`, `rcvd`, `skip`, postage in cents), mark a batch mailed (postage defaults by destination) |
| `GET /api/qsl/qso/:id`, `POST /api/qsl/qso/:id/received` | the card for one QSO; a card arrived (queues a reply when none went out) |
| `GET`/`POST /api/qsl/scans`, `PUT`/`DELETE …/:id`, `…/:id/match`, `…/:id/image` | card scans (data URL upload, stored under `qsl-scans/` in the data folder), matched to a QSO |
| `GET /api/qsl/labels?kind=qso\|address&ids=`, `PUT /api/qsl/settings` | a printable 30-up label sheet (QSO data for the card back, or addresses from the lookup); stamp prices and the return address |
| `POST /api/stations`, `PUT`/`DELETE /api/stations/:id` | add, edit, archive or delete a station profile (`kind` fixed, portable or mobile, `name`, `callsign`, `grid`, `from`, `to`, `state`, `county`, zones, `rig`, `antenna`, `upload`, `archive`, `tqslLocation`). Writes `stations.yaml` (comments kept, the previous file as `stations.yaml.prev`), reloads it and re-sorts the log; a profile with QSOs can only be archived |
| `PUT /api/stations/:id/position` | where a mobile profile is now (`grid`, `state`, `county`); new QSOs carry it, and at upload each grid gets its own TQSL location |
| `GET /api/scanner`, `POST /api/scanner/start` | the scan, the memory groups it can scan, and the activity log; start one (`rig`, `groups` or `range` `{ fromHz, toHz, stepHz, mode }`, `threshold` dB from S9, `dwellMs`, `hangS`). It runs on the server and retunes the rig over rigctld |
| `POST /api/scanner/stop`, `pause`, `resume`, `skip`, `lockout`, `DELETE /api/scanner/hits` | steer a running scan; `lockout` takes `{ freq }` (default the current channel) or `{ clear: true }` |
| `GET`/`POST`/`PUT /api/sats/track`, `POST /api/sats/track/stop` | Doppler tracking: arm for a satellite's pass (`norad`, optional `aos`, `rig`, `intervalS`); from AOS to LOS the server sets the rig's receive frequency to the shifted downlink and, through split (VFO B), the transmit frequency to the pre-shifted uplink. It never retunes while PTT is on; `PUT { offsetHz }` moves within a linear passband |
| `GET /api/rigs/:id/radio`, `POST /api/rigs/:id/radio/write`, `read`, `import` | the radio's memories over rigctld, as a job the page polls: `write` puts the radio's channel plan into its memories (frequency, mode, shift and offset, tone; names cannot be set through hamlib) and reads each one back; `read` (`from`, `to`) lists what is in them; `import` adds what was read to the library and the plan |
| `GET /api/wsjtx`, `POST /api/wsjtx/reply`, `halt`, `freetext` | WSJT-X or JTDX over its UDP link: set its UDP Server to this server, port `W1GIV_WSJTX_PORT` (default 2237, `off` or `0` to disable). Only senders in `W1GIV_WSJTX_ALLOW` are heard (addresses or IPv4 CIDRs, `!` excludes; default loopback and the private ranges). Status, the last decodes (each marked with what the log still needs) and the QSOs it logged, which go into the main log with the active rig. `reply` `{ seq }` answers a decode like a double-click; `halt` `{ autoOnly }`; `freetext` `{ text, send }`. `W1GIV_WSJTX_ADVERTISE` is the address the page tells you to enter. Use unicast (the server's address); a multicast group (224.0.0.x) does not cross the container's port mapping. QSOs WSJT-X logged while this server was down never arrive over UDP: import WSJT-X's own `wsjtx_log.adi` on the Logbook page and the duplicates merge. A QSO no live profile takes is held, not lost: `GET /api/wsjtx/pending`, `POST /api/wsjtx/pending/retry` `{ id? }`, `DELETE /api/wsjtx/pending/:id` |
| `POST /api/wsjtx/configure`, `clear`, `replay`, `location`, `configuration`, `tries`, `swr` | WSJT-X settings its UDP link allows (mode, submode, T/R period, tolerance, fast mode, Rx offset, work a call); `tries` `{ tries }` is how many calls a station that does not answer gets (1 by default, 0 = keep calling); `swr` `{ warn, stop }` sets the SWR guard (default 2 and 3) |
| `GET /api/who?calls=A,B` | First name and place for each call, from the lookup cache (30 days); missing ones are looked up in the background, one at a time |
| `GET /api/psk` | PSK Reporter reception reports of the live station's call (polled every 5 minutes, kept 7 days): receivers with distance and bearing, per band, an SNR trend. `?minutes= &band= &mode=`. `W1GIV_PSK=off` stops the polling and the live feed; `W1GIV_PSK_MQTT=off` (or host:port) only the live feed; `W1GIV_LOTW_USERS=off` the weekly LoTW user list |
| `POST /api/tune`, `GET /api/tune` | Key a carrier on the active rig and read SWR, forward power and ALC: `{ mode: RTTY\|FM\|AM, watts (1 to 25), seconds (1 to 10) }`, or a sweep with `{ lo, hi, points }` (Hz, one band). Refused while transmitting; WSJT-X auto TX is stopped first; frequency, mode and power are put back. GET: the last result per band |
| `GET /api/health` | every outside feed (solar, cluster, RBN, POTA, satellite elements and transmitters, cty.csv, the net and hamfest sheets, the FCC build, the WSJT-X listener, LoTW, QRZ Logbook, Club Log, contests) with its last success and whether it is stale. `summary` is `ok` or `stale: <feeds>` for feeds that alert (Uptime Kuma reads it); `?strict=1` answers 503 instead when one is stale |
| `GET /api/reminders/settings`, `PUT /api/reminders/nets/:key`, `POST /api/reminders/sats`, `DELETE /api/reminders/sats/:id` | reminder choices: a followed directory net's `leadMin` (or null), a chosen pass (`norad`, `sat`, `aos`, `los`, `leadMin`); your own nets keep theirs in `reminderMin` |
| `GET`/`POST /api/rigs`, `PUT`/`DELETE /api/rigs/:id` | rig inventory: `name`, `maker`, `model`, `kind` (transceiver, receiver, accessory), `bands`, `modes`, `maxPower`, `control` (rigctld, manual, none), `rigctld` (`host:port` of hamlib's rigctld, see `pi/`), `hamlibModel`, `civ`, `notes`, `channels`, `sort`, `preset: { antennaId, power }`; QSO counts from `MY_RIG` |
| `POST /api/rigs/:id/activate`, `GET /api/rigs/active` | the active rig (one at a time) |
| `POST /api/rigs/import` | seed or update the inventory: a JSON list of rigs, or `{ antennas, rigs, memories }`; upserts by name, a rig's `preset.antenna` may name an antenna; all or nothing |
| `GET /api/rigs/:id/state` | live state through rigctld (`:id` may be `active`): `status` (online, offline, unconfigured, manual, none), `freq` Hz, `mode`, `strength` (dB over S9), `powerLevel`, `power` W, `swr`, `ptt`, `error`. Polled about once a second while watched, stopped ~5 s after the last watcher |
| `GET /api/rigs/:id/stream`, `GET /api/rigs/stream` | the same as server-sent events, for one rig (`active` follows the active rig) or all rigs keyed by id |
| `POST /api/rigs/:id/set` | tune through rigctld: `{ freq: Hz, mode: "USB", passband: Hz }`; 503 when rigctld does not answer |
| `GET`/`POST /api/rigs/antennas`, `PUT`/`DELETE /api/rigs/antennas/:id` | antennas: `name`, `type`, `bands`, `status` (up, stored, planned, retired), `notes` |
| `GET`/`POST /api/rigs/memories`, `PUT`/`DELETE /api/rigs/memories/:id` | memory channel library: `name`, `freq` Hz, `mode`, `offset` Hz, `toneMode`, `tone`, `group`, `notes`, `radios: [{ rig, channel }]` |
| `POST /api/rigs/memories/:id/radios`, `DELETE /api/rigs/memories/:id/radios/:rig` | put an entry in a radio's channel plan (`{ rig, channel? }`, next free channel by default) or take it out |
| `POST /api/rigs/memories/import`, `GET /api/rigs/memories.csv` | CHIRP CSV in (body; `?group= &rig=`; duplicates by name and frequency skipped) and out (`?rig=` for one radio's channel plan) |
| `GET /api/rigs/sweeps`, `POST /api/rigs/antennas/:id/sweeps`, `GET /api/rigs/sweeps/:id.s1p`, `DELETE /api/rigs/sweeps/:id` | older plain `.s1p` sweeps (`?name=`), stored with SWR points; the NanoVNA routes below replace them |
| `GET /api/vna/status`, `POST /api/vna/agent`, `POST /api/vna/agent/result` | the NanoVNA helper on the shack PC (online, analyser present, port), the device, the running job, calibrations and their age, whether transmitting is held. The helper long-polls `agent` for a job (a list of shell commands) and posts the output to `agent/result` |
| `GET /api/vna/profiles`, `PUT`/`DELETE /api/vna/profiles/:id` | how each antenna is measured: `{ template }` or `{ profile: { kind (resonant, multiband, broadband), bands, sweeps [{ name, start, stop MHz, points, analyze }], bandPoints, bandMargin, average, dtfSweep, markers, z0, coax { type, lengthFt, vf }, location, connect, thresholds } }` |
| `POST /api/vna/calibrate`, `POST /api/vna/calibrate/cancel` | `{ standard: open\|short\|load, antennas? }`: one standard at a time over every sweep grid of the profiled antennas; after the load the terms are checked, solved and saved, and the load is measured again as a check |
| `POST /api/vna/measure`, `GET /api/vna/job`, `POST /api/vna/live` | measure an antenna (`antenna`, `location`, `note`) as a job; `live` is one quick calibrated sweep (`antenna`, `sweep` or `start`, `stop`, `points` up to 401) for trimming or wiggling connectors |
| `GET /api/vna/scans?antenna=`, `GET`/`DELETE /api/vna/scans/:id`, `GET /api/vna/scans/:id.s1p`, `POST /api/vna/scans/:id/baseline` | scans and their analysis: band table, dips, markers, curves, Smith chart, distance to fault, comparisons with the baseline and previous scan from the same place, verdict |
| `POST /api/vna/import` | a `.s1p` file, a raw field capture (calibrated here, needs a calibration), or a saved scan (`importKey` makes it import once); `?antenna= &location= &note= &taken= &name=` |
| `GET`/`POST /api/rigs/abtests`, `DELETE /api/rigs/abtests/:id`, `GET /api/rigs/abtests/:id/result` | WSPR A/B tests (`a`, `b` antenna ids, `band`, `method` sequential or alternating, `days`, `start`): spots, reporters, power-normalised median SNR difference over common reporters, per UTC hour, from the station's own spots on wspr.live (cached 10 min while running, kept once finished) |

## CLI

`w1giv serve | sync [--no-upload] | pull | upload [--dry-run] | requeue | import <files...> | status [--json] |
qsos [-s station] [-n N] | export [-s station] | stations | reassign | inbox | cert list|request|import|backup |
qrz sync [-s station] [--retry-errors] | qrz status [--json] | clublog sync [--retry-errors] [--allow-deletes] |
clublog status [--json]`

## Develop

```sh
corepack enable && yarn install
yarn test && yarn typecheck
yarn screenshots
```

TQSL comes from the Debian `trustedqsl` package; `native/tqsl-crq.cpp` is a small helper built against its
`tqsllib` for the certificate jobs TQSL only offers in its GUI.

## License

AGPL-3.0-only. TrustedQSL is ARRL's, under its own license.
