---
description: W1GIV's HTTP API, every route the web app uses, for scripts and other programs on your network.
---

# HTTP API

Also: `GET /api/version` (version, commit, database schema, source of this version, and each paired station app's name, version and whether it is heard), `GET /licenses` (third-party
notices), `GET /api/setup` and `GET`/`PUT /api/settings` (the setup steps and settings, secrets shown by their last
four characters only), and the station app's own routes under `/api/station/` (a pairing code, then the station's token).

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
| `GET /api/hamqth` | HamQTH: `linked`, `login` (the callsign, or the key's last four characters), the callsigns, counts (`uploaded`, `waiting`, `error`, `matched`), `holdUntil` (a 429), `loginRefused`, the last run; `running`. `GET /api/qsos/:id` carries the QSO's `hamqth` state |
| `POST /api/hamqth/sync` | run the HamQTH sync now (`?retry=errors` sends refused QSOs again): the result, or 202 `{ running: true }` after 20 s; 409 while one runs |
| `GET /api/wrl` | World Radio League: `linked`, counts (`uploaded`, `waiting`, `error`), `holdUntil` (a 429), `keyRefused`, the last run; `running`. `GET /api/qsos/:id` carries the QSO's `wrl` state |
| `POST /api/wrl/sync` | run the World Radio League sync now (`?retry=errors` sends refused QSOs again): the result, or 202 `{ running: true }` after 20 s; 409 while one runs |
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
| `GET /api/psk` | PSK Reporter reception reports of the live station's call (polled every 20 minutes, with the live feed between, kept for good): receivers with distance and bearing, per band, an SNR trend. `?minutes= &band= &mode=`. `W1GIV_PSK=off` stops the polling and the live feed; `W1GIV_PSK_MQTT=off` (or host:port) only the live feed; `W1GIV_LOTW_USERS=off` the weekly LoTW user list |
| `POST /api/tune`, `GET /api/tune` | Key a carrier on the active rig and read SWR, forward power and ALC: `{ mode: RTTY\|FM\|AM, watts (1 to 25), seconds (1 to 10) }`, or a sweep with `{ lo, hi, points }` (Hz, one band). Refused while transmitting; WSJT-X auto TX is stopped first; frequency, mode and power are put back. GET: the last result per band |
| `GET /api/health` | every outside feed (solar, cluster, RBN, POTA, satellite elements and transmitters, cty.csv, the net and hamfest sheets, the FCC build, the WSJT-X listener, LoTW, QRZ Logbook, Club Log, HamQTH, World Radio League, contests) with its last success and whether it is stale. `summary` is `ok` or `stale: <feeds>` for feeds that alert (Uptime Kuma reads it); `?strict=1` answers 503 instead when one is stale |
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

