---
description: Everything the W1GIV web app does, page by page, and how the log stays in step with LoTW, QRZ, Club Log, HamQTH and World Radio League.
---

# What the web app does

## Pages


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
- Radios are controlled through hamlib's `rigctld`: see [Radios](../station/radios.md).
- **NanoVNA from the site.** A NanoVNA-H4 (DiSlord firmware) on the station computer is driven by the station app,
  which takes jobs from the server and opens the serial port only while one runs. The server does the rest: open/short/load calibration per sweep grid, chunked scans with the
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

### SSTV (the Digital page's SSTV tab)

- **Switch to SSTV** holds WSJT-X and tunes the band's SSTV frequency (14.230 MHz on 20 m) in USB data; **Back to FT8**
  puts the radio and WSJT-X back. Nothing changes until you press it.
- **Pictures as they come in**, in fourteen modes (Robot, Martin, Scottie, PD), each kept with the sender's call when it
  sent an FSK ID. **Log** puts the contact in the log in one click, prefilled; **Reply** sets up a card back in their mode.
- **Send a picture**: a CQ, Reply or 73 card over one of your photos, sent only when you press Send, at the power the
  radio is set to. Stop and Halt TX end it at once.
- **Listen to the ISS** on its next pass, receive only, with Doppler tuning.

| | |
|---|---|
| ![Band activity](../screenshots/web/digital-activity.png) | ![In QSO](../screenshots/web/digital-qso.png) |
| ![Heard by](../screenshots/web/heard-by.png) | ![Worked All States](../screenshots/web/awards-was.png) |

![Tune and SWR sweep](../screenshots/web/tune-sweep.png)

The whole page in Advanced view: [digital-advanced](../screenshots/web/digital-advanced.png).

Anywhere in the app: click a callsign for its panel (history, what it would add to your awards, QRZ), or press Ctrl-K
to search pages and calls. `web/src/sources.ts` lists every panel as real or mock, and a test keeps it honest.


## The log

- **Station locations stay separate.** Each QSO belongs to exactly one station profile (`stations.yaml`). The grid
  it was logged from decides; a QSO with no grid falls back to the profile's dates; one that matches nothing stays
  `unassigned` and is never uploaded. Moving house means a new profile, and the old one becomes an **archive**:
  its history stays, nothing new can be logged to it, nothing from it is uploaded.
- **Pulls everything from LoTW** (`lotwreport.adi`): every accepted QSO and every QSL, incrementally from the
  watermarks LoTW returns, with your own station details and the other station's (DXCC, zones, state, county,
  grid). A bad login or a truncated report is an error, never "no new QSOs".
- **Uploads what LoTW is missing**, signed with your certificate through ARRL's TrustedQSL library (tqsllib), each
  station's QSOs with its own TQSL station location (written from `stations.yaml`). Then pulls again to confirm, and flags anything TQSL
  called uploaded that LoTW still doesn't show after 72 hours, and queues it again.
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
- **HamQTH.** Every QSO of every profile goes to the HamQTH log of the profile's callsign with the nightly sync or the
  Sync HamQTH button, never after each contact. Up to 200 changes go one at a time; more go as one file that replaces
  the log there, and HamQTH emails you the result. If HamQTH already holds a log W1GIV did not send, it is never
  replaced: QSOs are added one at a time, at most 1000 a run. Each night up to 300 QSOs are looked up in the other
  station's HamQTH log by date and band; a hit shows on the QSO and never counts for awards.
- **World Radio League.** Every station profile's QSOs go to a logbook of their own on your account, named after the
  profile, each with its own station callsign and grid, with the nightly sync or the Sync WRL button, never after each contact. Up to 200 new QSOs go one at a time;
  more go as one file it imports in a few minutes. A QSO it already holds is not stored twice. It confirms contacts on
  its own site, and its API does not say which, so they do not show here.

