---
description: Every W1GIV setting, in the web app and as environment variables, and which one wins.
---

# Configuration

Most settings are on the **Settings** page and stored on the server (passwords and keys encrypted with
`data/secret.key`). Each one can also be an environment variable, in `.env` beside `compose.yaml`: then the variable
wins, and Settings shows it as "set by the environment". A change to some of them needs a restart, which Settings
offers.

Station profiles (call sign, grid, dates, zones, rig, antenna, upload or archive) live in `stations.yaml` in the data
folder; the Station Profiles page writes it. `stations.example.yaml` in the repository shows every field.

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
| `HAMQTH_API_KEY` | HamQTH API key (`hqk_...`: Modify profile, Account & privacy, Apps and API keys). Never logged or served; the API shows only the last four characters |
| `HAMQTH_USERNAME`, `HAMQTH_PASSWORD` | HamQTH callsign and password, used only without an API key. Neither set: HamQTH is off |
| `WRL_API_KEY` | World Radio League API key (`wrl_live_...`: Integrations, Developer API). Never logged or served. Not set: World Radio League is off |
| `W1GIV_DATA` | data directory (default `/data` in the image): `w1giv.sqlite`, `stations.yaml`, `tqsl/` |
| `SATS_TLE_URL` | satellite elements, TLE format (default: CelesTrak's amateur group), fetched at most every 12 h |
| `SATS_ACTIVE` | comma-separated NORAD catalog numbers treated as active (default: a curated list of working voice and FM birds: ISS, SO-50, RS-44, FO-29, AO-7, PO-101, AO-91, AO-123) |
| `SATS_TX_URL` | satellite transmitters JSON (default: the SatNOGS DB), fetched daily; `off` skips it |
| `W1GIV_DXCLUSTER` | DX cluster for live spots, `host:port`, or several comma-separated (the next is tried when one drops or stays silent for 90 s after login; default `dxc.ve7cc.net:23`), logged in with the first live station's callsign; `off` disables it |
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
| `W1GIV_DIRECTORY_TZ` | time zone the two sheets are written in (default: the server's `TZ`); your own nets and the calendar use `TZ` (default `Etc/UTC`) |
| `W1GIV_LICENSE_CLASS` | your US license class: `technician`, `general`, `advanced`, `extra`, or `other` (not a US license: nothing is checked). Keeps WSJT-X inside your data segments and Tune inside your privileges |
| `W1GIV_HOSTS` | the names the site is reached by, comma separated (for example `w1giv.example.net`). Requests naming another host are refused (DNS rebinding). Empty: any |
| `W1GIV_WSJTX_PORT` | the UDP port WSJT-X reports to (default `2237`). The compose file publishes the same number, and the station app is told it. `off` turns the listener off: then also delete the WSJT-X line under `ports:` in `compose.yaml`, or Compose refuses the file |
| `W1GIV_WSJTX_ALLOW` | who may send WSJT-X traffic: addresses or IPv4 ranges, `!` excludes (default loopback and the private ranges). A sender proves nothing about itself, so name only the station computer. With two of them, name each by its own address: only then are both trusted at the same time |
| `W1GIV_BIND` | `compose.yaml` only: the one address of the computer to listen on (default all its IPv4 addresses) |
| `W1GIV_WSJTX_ADVERTISE` | the address the station app tells WSJT-X to send to (default: the address the station app reaches the server by) |
| `W1GIV_60M_GAIN_DBD` | your 60 m antenna's gain in dBd, for the ERP limit (default 0) |
| `W1GIV_PSK`, `W1GIV_PSK_MQTT` | `off` stops polling PSK Reporter for who heard you, or only its live feed |
| `W1GIV_LOTW_USERS` | `off` stops the weekly download of LoTW's user list |
| `W1GIV_SOURCE_URL` | where the source of a modified version is, shown in Settings (AGPL section 13); set it when you run your own changes |
| `TZ`, `PORT`, `HOST` | time zone (default UTC in the image), HTTP port and address (`8080`, `0.0.0.0` in the image) |

## The certificate from the command line

The setup wizard does this in the browser. Without it:

```sh
docker compose exec -e CRQ_CALL=N0CALL -e CRQ_NAME="..." -e CRQ_ADDR1="..." -e CRQ_CITY=... -e CRQ_STATE=.. \
  -e CRQ_ZIP=..... -e CRQ_EMAIL=you@example.com -e CRQ_NOT_BEFORE=2015-01-01 w1giv w1giv cert request /data/N0CALL.tq5
```

Upload the `.tq5` on the LoTW website, then put the `.tq6` ARRL emails back into the inbox folder (`W1GIV_INBOX`) or
upload it on the Setup page.
