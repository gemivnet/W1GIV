---
description: W1GIV's licence, the software and data it includes or uses, trademarks, and what it sends to outside services.
---

# Licences and credits

## W1GIV

W1GIV is free software under the [GNU Affero General Public License v3.0](https://github.com/gemivnet/W1GIV/blob/main/LICENSE)
(only), with an [additional permission](https://github.com/gemivnet/W1GIV/blob/main/LICENSE-EXCEPTION.txt) to link
with ARRL's TrustedQSL library. It comes with no warranty of any kind, and its authors are not liable for any damage
or rule violation from its use (sections 15 and 16 of the licence).

If you run a modified W1GIV for other people on a network, the AGPL asks you to offer them its source: set
`W1GIV_SOURCE_URL` to where it is, and Settings links to it.

## What it includes

Every release lists the licence of each piece in `THIRD_PARTY_NOTICES.txt` (also served by the server at
`/licenses`, and installed with the Windows app), and where to get the source of everything in the images in
`SOURCES.md`. In short:

- **Node.js** (MIT and others) runs the server and the station app.
- **TrustedQSL** (ARRL's tqsllib, its own licence) signs LoTW uploads.
- **WSJT-X** 3.0.2 by Joe Taylor, K1JT, and contributors (GPL-3.0), with **Hamlib** 4.7.1 (LGPL-2.1 and GPL-2.0),
  in the headless station image. Their source is on the release
  [sources-wsjtx-3.0.2](https://github.com/gemivnet/W1GIV/releases/tag/sources-wsjtx-3.0.2).
- **React**, **topojson-client**, **world-atlas**, **satellite.js**, **commander**, **yaml** and the fonts **Inter**
  and **JetBrains Mono** (SIL Open Font License), served from your own server.
- **Map data**: Natural Earth (public domain); the CQ and ITU zone outlines are simplified from
  [HB9HIL's hamradio-zones-geojson](https://github.com/HB9HIL/hamradio-zones-geojson) (MIT).
- **Country data**: derived from the country files by Jim Reisert, AD1C ([country-files.com](https://www.country-files.com)),
  downloaded weekly.

## Data from outside services

The server fetches public data and shows where it came from:

| From | What | Terms |
|---|---|---|
| [SatNOGS DB](https://db.satnogs.org/) | satellite transmitter frequencies | CC BY-SA 4.0 |
| [CelesTrak](https://celestrak.org/) | satellite orbital elements | its usage policy (limits on how often to fetch) |
| [N0NBH, hamqsl.com](https://www.hamqsl.com/solar.html) | solar and band conditions | credit to N0NBH and hamqsl.com, kept on every page that shows it |
| [wspr.live](https://wspr.live/) | WSPR spots for antenna comparisons | free for non-commercial use whose results are free to everyone |
| [eCFR](https://www.ecfr.gov/current/title-47/part-97) | 47 CFR Part 97 | US Government work |
| [PSK Reporter](https://pskreporter.info/) | who heard you | |
| [HamQTH.com](https://www.hamqth.com/) | whether a QSO is in the other station's HamQTH log | free; asks to be named where its data is shown. Data provided by HamQTH.com |
| DX cluster, RBN, [POTA](https://pota.app/), [callook.info](https://callook.info/), [WA7BNM contest calendar](https://www.contestcalendar.com/) | spots, lookups, contests | |

The Part 97 page shows text from the eCFR, which may lag the official Code of Federal Regulations and the Federal
Register. Its station notes are plain-language readings, not legal advice.

## What W1GIV sends out

Only what you set up: your log to LoTW, QRZ Logbook, Club Log, HamQTH and World Radio League with your logins; your call sign as the DX cluster
login; the calls you look up, to callook.info and QRZ; your call sign when it asks PSK Reporter and wspr.live who
heard you. **PSK Reporter**: if you turn it on (it is off on a new install), W1GIV reports the stations
you decode, which publishes your call sign, grid square and antenna on pskreporter.info. Nothing goes to the W1GIV
project: no telemetry, no update check except the station app reading the release files on GitHub.

## Trademarks

W1GIV is an independent project. It is not affiliated with or endorsed by ARRL, QRZ.com, Club Log, HamQTH, World Radio League, the WSJT-X
developers, Icom or any other organization named here. Logbook of The World, LoTW and ARRL are marks of the American
Radio Relay League. WSJT-X is free software by Joe Taylor, K1JT, and contributors, under the GNU GPL v3.
