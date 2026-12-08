# w1giv

A self-hosted backend for running a ham radio station: one log for every QSO you have ever made, split by the
station location you made it from, kept in step with ARRL's **Logbook of The World** in both directions, and
served over a small HTTP API for whatever front end you put on top.

It is the first piece of a catch-all station manager (rigs, logging, QSLs, awards, spots). Today it does the
log and LoTW.

![w1giv status](docs/screenshots/status.svg)

![w1giv qsos](docs/screenshots/qsos.svg)

*Screenshots are generated from sample data by `yarn screenshots` and refreshed by CI on every push.*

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

The API has no login: publish it on localhost or a private network only.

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
| `GET /api/qsos` | QSOs as JSON, newest first: `?station= &since= &until= &call= &lotw= &limit= &offset=` |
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
