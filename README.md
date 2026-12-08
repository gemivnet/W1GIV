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

More: [digital](docs/screenshots/web/digital.png), [rigs](docs/screenshots/web/rigs.png),
[memories](docs/screenshots/web/memories.png), [scanner](docs/screenshots/web/scanner.png),
[antenna lab](docs/screenshots/web/antenna-lab.png), [spots](docs/screenshots/web/spots.png),
[satellites](docs/screenshots/web/satellites.png), [nets](docs/screenshots/web/nets.png), and on a phone:
[operate](docs/screenshots/web/operate-phone.png), [logbook](docs/screenshots/web/logbook-phone.png).

*Screenshots are rendered from invented demo data by `yarn screenshots` and refreshed by CI on every push.*

## The web app

`w1giv serve` serves it at `/`. Live today, on real data: **Operate** (log a contact, recent QSOs, worked-before),
**Logbook** (search, filters, ADIF import and export, LoTW pull), **QSO detail**, **QSL cards** (LoTW
confirmations), **Awards** (DXCC and WAS from the log), **Contest** (the
[WA7BNM contest calendar](https://www.contestcalendar.com/)) and **Station profiles** (with LoTW certificate
state). Screens whose backend does not exist yet (rig control, digital modes, scanner, spots, satellites, nets,
antenna lab, memories, contest logging, paper QSLs) show example data marked **Sample data**, so the whole app
can be used and judged while those pieces are built.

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
| `SYNC_AT` | nightly sync time, `HH:MM` in `TZ` (default `03:30`) |
| `KUMA_PUSH_URL` | push-monitor URL, called with `status=up/down` after each sync |
| `W1GIV_DATA` | data directory (default `/data` in the image): `w1giv.sqlite`, `stations.yaml`, `tqsl/` |

### A new LoTW certificate

```sh
docker exec -e CRQ_CALL=N0CALL -e CRQ_NAME="..." -e CRQ_ADDR1="..." -e CRQ_CITY=... -e CRQ_STATE=.. \
  -e CRQ_ZIP=..... -e CRQ_EMAIL=you@example.com -e CRQ_NOT_BEFORE=2015-01-01 w1giv w1giv cert request /data/N0CALL.tq5
```

Upload the `.tq5` on the LoTW website (or let ARRL's instructions guide you), then put the `.tq6` they email
back into the inbox folder.

## API

| | |
|---|---|
| `GET /healthz` | liveness |
| `GET /api/status` | per-station counts, certificate state, watermarks, last sync, recent events |
| `GET /api/stations` | station profiles |
| `GET /api/qsos` | QSOs as JSON, newest first: `?station= &since= &until= &call= &lotw= &q= &band= &mode= &confirmed= &archive=false &sort=qsl &limit= &offset=`; total in `X-Total-Count` |
| `GET /api/facets` | bands and modes in the log |
| `GET /api/awards` | DXCC and WAS progress (`?station=`), from QSOs whose DXCC entity is known |
| `GET /api/contests` | the WA7BNM contest calendar, next 8 days, cached 6 h |
| `GET /api/qsos.adi` | the same, as ADIF |
| `GET /api/qsos/:id` | one QSO with every ADIF field |
| `POST /api/qsos` | log QSOs: JSON (an object or array of ADIF fields) or an ADIF body. Refused whole (422) if any QSO would land on an archive or on no station |
| `POST /api/sync` | run the LoTW sync now (`?upload=false` to only pull) |

## CLI

`w1giv serve | sync [--no-upload] | pull | upload [--dry-run] | requeue | import <files...> | status [--json] |
qsos [-s station] [-n N] | export [-s station] | stations | reassign | inbox | cert list|request|import|backup`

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
