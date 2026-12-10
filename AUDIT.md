# Adversarial audit, 2026-12-10

Eight independent auditors (Opus), one area each: on-air safety, the Digital page as its operator, the calling advice
checked against real history, the log with LoTW and QRZ, awards and spots, radios and contests, every page by eye,
and security with speed. Four fixers worked from their reports. Then two skeptics attacked the fixes themselves, which
found 17 more problems, most of them made by the fixes. All were fixed before the second deploy. The suite went
from 394 tests to 514.

## Where the earlier work was wrong

| Said or shipped before | What was true | Now |
|---|---|---|
| "Halt TX stops everything" | A CQ waiting for WSJT-X to restart was sent afterwards, hours later if need be, and Enable Tx pressed | Halt cancels every planned transmission, goes to every WSJT-X and is sent again until transmit is off |
| Auto-tune presses TUNE "on a band change" | A radio switched on (dial 0, then a band) counted as one, so it keyed by itself | Only a change from one real band to another; never on a voice frequency |
| The `c` key called CQ | One stray key press transmitted | Removed; nothing on the keyboard transmits but Enter on a chosen row |
| Receivers near a station are evidence it hears you | Backtest of 119 calls: no better than chance (25%, against 57% for a station that reported hearing us) | Only the station's own report, or a close neighbor's, counts |
| The Performance page was slow | It stopped the whole server, Halt included (0.4 s then, 43 s at a million rows) | Heavy questions run in a worker thread |
| "Wait for a busy log" made writes safe | Halt waited too, up to 30 s, and could be refused | What drives the radio never waits for the log |
| A kept log form is convenient | It logged one station's grid on another | The form remembers which fields the lookup filled in |

## What was fixed, by area

| Area | Main findings |
|---|---|
| On-air safety | Halt and auto-tune as above; retuning takes WSJT-X off transmit first (spots, scanner, Doppler, memories); tune carrier comes off when the server stops, when the link is lost and at the next start; at most four automatic replies per click; click guards on buttons that swap places; CW respects the NanoVNA hold; the radio is unkeyed when WSJT-X dies in a transmission |
| Digital operator | "Pick it back up" appears at once; the reason a try failed shows on the strip; a contact not logged keeps its button; calls to you first in each period; a lost 73 can be sent again without logging twice; sounds only for what just happened; Halt on screen at every size |
| Advice | Callers rank first; a station is dropped after four missed calls; the session odds count only judged tries |
| Log, LoTW, QRZ | QSOs edited or refused during an upload; ids never reused; a busted QSO never sent again, even from a re-imported file; a QSO the disk could not take is kept and retried; a sync lock survives neither a restart nor a busy moment |
| Awards, spots | What the sponsors exclude (60 m, repeaters, satellites) counts for nothing; states from the grid, not a license address far from it |
| Radios, contests | Contest exchanges, modes, dates and multipliers against the sponsors' rules; tuning inside the license's segments; Doppler follows the transponder picked |
| Pages | Error boundary with a Halt button; dead servers shown as dead; labels for screen readers |
| Security, speed | Cross-site requests, junk UDP, oversized bodies; one event stream per rig; Digital's award lookup no longer scans a table per station |

Not provable off the air: whether WSJT-X takes the rescue and tail-end clicks. Left as they are: the callsign in a row
opens its panel instead of answering, and the transmit meters move the sidebar menu down while transmitting.

# Adversarial audit, 2026-12-08

Six independent auditors (Opus), one area each, read the code and the running app and tried to break it: operations
and monitoring, the maths (Doppler, zones, dates, parsing), rig control safety, security, log integrity and LoTW, and
the UI by Playwright at 1440 and 390 px. Each finding was then reproduced or knocked down before anything was
changed. Everything that held was fixed in the same day and is covered by a regression test, a screenshot or a probe
of the live server.

Verdicts: CONFIRMED (reproduced), PARTLY (true in a narrower form, the narrower form fixed), REFUTED (not a defect,
with the reason).

## Where the earlier work was wrong

| Said before the audit | What was true | Now |
|---|---|---|
| "Every feed is green" on the health check | The net sheet refreshes twice a day but was held to 12 hours, so it would have alarmed every evening; RBN and POTA were judged by "last spot", not "last successful read" | Nets 30 h; RBN and POTA judged by `okAt` (last good line or poll) |
| The Kuma alert "names the stale feed" | Kuma's keyword check only reports "keyword not found" | Kuma reads `summary` as JSON (`ok` or `stale: <feeds>`) |
| Doppler tracking "holds while you transmit" | The PTT reply is `PTT: 1`; the code compared the raw line to `'1'`, so it never saw TX and retuned anyway. The same parsing bug made the scanner's and memory job's VFO restore read NaN | `first()` strips the key; PTT now fails closed (anything but `0`, or unreadable, holds) |
| Writing memories to the radio was "verified" | It was verified only against hamlib's dummy rig, whose memory emulation does not round trip, so the check could not fail | The read-back now moves the VFO away first, a dummy run honestly reports "not verified", and the rig's whole VFO state is put back and checked |
| The write gate on the proxy limits changes to the house LAN | `$remote_addr` is rewritten from a client-sent `X-Real-IP` for private sources, so the gate could be forged | The gate reads the socket address, and the app itself refuses writes without its own header |

## Operations (O)

| # | Finding | Verdict | Fix |
|---|---|---|---|
| O1 | Net sheet health limit 12 h false-alarms nightly | CONFIRMED | 30 h |
| O2 | WSJT-X UDP accepted from any sender | CONFIRMED | `W1GIV_WSJTX_ALLOW` CIDR allowlist with `!` exclusions; the tailnet relay is excluded in production |
| O3 | Unbounded WSJT-X instances and packet size | CONFIRMED | 16 KB packets, 64-char ids, 8 instances, 10 min eviction, instance pinned to its address |
| O4 | RBN/POTA staleness measured from the last spot | CONFIRMED | `okAt` per source |
| O5 | Kuma alert text does not name the feed | CONFIRMED | JSON query on `summary` |
| O6 | The UDP port binds the server's LAN address, which could move | REFUTED | The router holds a DHCP reservation for it |
| O7 | Health had no tests | CONFIRMED | Table tests (`test/health.test.ts`) |
| O8 | SIGTERM did not stop features or close the database | CONFIRMED | Signal handler plus `init: true` |
| O9 | An unhandled rejection in a timer could kill the server | CONFIRMED | Logged, timers catch |
| O10 | Satellite elements and transmitters shared one error | CONFIRMED | Separate errors |
| O11 | README API rows wrong or missing | CONFIRMED | Fixed, plus the write header, allowlist and held QSOs |

## Maths (M)

| # | Finding | Verdict | Fix |
|---|---|---|---|
| M1 | Zones typed once never re-derive when the grid changes | CONFIRMED | A zone equal to the old derived value is re-derived; mobile zones come from the position |
| M2 | A `/R` rover resolved to European Russia | CONFIRMED | `/R`, `/RV`, `/T` dropped before lookup |
| M3 | Fox/Hound messages parsed the wrong call | CONFIRMED | Parsed |
| M4 | `CQ 290`, `R` before a grid, `<call>` hashes misparsed | CONFIRMED | Parsed |
| M5 | Doppler from a 4-character grid is up to 2 kHz off on 70 cm | CONFIRMED | Arming refuses a grid under 6 characters |
| M6 | Receive is not retuned during TX | PARTLY | The IC-7100 is not full duplex, so holding is right; each retune now aims half an interval ahead |
| M7 | WSJT-X Julian day conversion | CONFIRMED | Fixed, tested against a known date |
| M8 | Heartbeat schema default | CONFIRMED | 2 |
| M9 | Bands 8/5/4 m and 13 cm up missing | CONFIRMED | Full ADIF band table |
| M10 | Inverting linear uplink fallback USB; 6 m mode guesses; multicast; needs per entity | PARTLY | LSB; 6 m MSK144/FT8/FM windows; multicast documented as unsupported. "Needed" is per band and mode, by design |

## Rig control (R)

| # | Finding | Verdict | Fix |
|---|---|---|---|
| R1 | Any web page in the browser could key the radio (CSRF) | CONFIRMED | Writes need `X-W1GIV: 1`, a same-site Origin and an allowed Host |
| R2 | Scanner, tracker, memory jobs and manual control interleave on one rig | CONFIRMED | Per-rig lease; "busy: X is using this rig" |
| R3 | Memory jobs leave shift, offset, tones, split changed | CONFIRMED | Whole VFO state saved, restored, checked |
| R4 | Doppler leaves split on and the VFOs moved | CONFIRMED | `S 0 VFOA` and both VFOs restored at every end |
| R5 | PTT check fails open | CONFIRMED | Fails closed; 5 unreadable cycles stop tracking |
| R6 | Scanner retunes while transmitting | CONFIRMED | Holds under TX |
| R7 | The watcher's idle close killed background jobs | CONFIRMED | Each job has its own connection |
| R8 | CHIRP "Duplex off" became a transmittable simplex channel | CONFIRMED | Kept receive-only, refused on write; DTCS/Cross warn; out-of-band splits rejected |
| R9 | Channel 0, out-of-range channels, Location ignored, overwrite blind | CONFIRMED | Range checked, Location kept, previous contents recorded and shown |
| R10 | No frequency or passband bounds; morse anywhere | CONFIRMED | 100 kHz to 10 GHz, 0 to 20000 Hz; morse only in CW inside a band, one at a time |
| R11 | Re-arm did not wait for the old tracker | CONFIRMED | Awaited, stop flag checked before each command |
| R12 | Any error marked a read unsupported forever | CONFIRMED | Only -11/-4, cleared on reconnect |
| R13 | Rig address could point anywhere (SSRF) | CONFIRMED | LAN addresses and `.lan`/`.local` names only |
| R14 | Scanner dwell unbounded below, no restore on stop | CONFIRMED | 150 ms minimum, frequency and mode restored |

## Security (S)

| # | Finding | Verdict | Fix |
|---|---|---|---|
| S1 | Proxy write gate forgeable with `X-Real-IP` | CONFIRMED | Gate on the socket address; forged header probed, 403 |
| S2 | CSRF | CONFIRMED | See R1 |
| S3 | UDP spoofing | CONFIRMED | See O2 |
| S4 | Old commits held real location data and a personal author email | CONFIRMED | History rewritten and force-pushed; commits use a noreply address |
| S5 | Grids and the QSL return address readable by GET | REFUTED | The name resolves only on the house LAN and tailnet, and the data is the owner's own |
| S6 | The Docker-bridge binding is reachable from other containers | PARTLY | Only the owner's containers run there; writes still need the header. Accepted |
| S7 | TQSL key password on the command line | CONFIRMED | Fixed the same day: the TQSL program crashed on the first real upload anyway, so signing moved into the tqsllib helper, which reads the password from its environment |
| S8 | Rig address SSRF | CONFIRMED | See R13 |
| S9 | DNS rebinding | CONFIRMED | `W1GIV_HOSTS` Host allowlist, 421 |
| S10 | Screenshot script inherited real credentials from the shell | CONFIRMED | Environment cleared first |

## Log and LoTW (L)

| # | Finding | Verdict | Fix |
|---|---|---|---|
| L1 | An undated portable or mobile profile orphaned history, and reassign moved uploaded rows | CONFIRMED | Dated outing, then fixed, then undated; portable needs a start date; sent rows never move |
| L2 | WSJT-X QSOs no profile took were lost; `/M` calls never matched | CONFIRMED | Held in `wsjtx_pending` with retry on the Digital page; base-call matching; mobile position stamped |
| L3 | Deleting a contest QSO deleted a main-log row others had merged into | CONFIRMED | Detach unless nothing else holds it |
| L4 | Fixing a busted call after upload did nothing | CONFIRMED | Corrected QSO added, old one marked |
| L5 | Reassign rewrote defaults of sent rows; archiving held earlier unsent QSOs | CONFIRMED | Only unsent rows; only QSOs after `to` held |
| L6 | Editing a mobile contest QSO took today's position | CONFIRMED | Original fields kept; back-dated QSOs use the profile grid |
| L7 | Profile dates compared as UTC days | CONFIRMED | Local days in the server's zone |
| L8 | Mobile upload groups' zones | CONFIRMED | From state and grid; a US group with no state is held |
| L9 | TQSL "some skipped" exit codes | CONFIRMED | Batch marked uploaded, only confirmed rows move on, unreported rows re-queued after 72 h |
| L10 | QSOs outside a profile's dates silently skipped | CONFIRMED | Event with the count |
| L11 | `/M` profile calls had no certificate | CONFIRMED | Base-call certificate and station call |
| L12 | Contest rules (ARRL DX, NAQP, IARU HQ, VHF rovers and month, CQ WW RTTY, Field Day bands, QSO party county, CNTY) | CONFIRMED | Each checked against the sponsor's rules and fixed; January VHF microwave points too |
| L13 | Cabrillo frequency 0 | CONFIRMED | Band designator |
| L14 | ADIF modes JS8, PSK31, DIGI | CONFIRMED | MFSK/JS8, PSK/PSK31, DIGI refused |
| L15 | Times without a zone read as server local | CONFIRMED | UTC, in contests and QSL |
| L16 | OPERATOR used as station call | CONFIRMED | Never |
| L17 | `stations.yaml` booleans, state case, duplicate locations | CONFIRMED | Parsed and refused clearly |
| L18 | SSB vs USB in local matching | PARTLY | `modeGroup` was right; one local check was not, fixed |
| L19 | A failed profile save left a half-written state | CONFIRMED | Rolled back |
| L20 | WSJT-X QSOs made while the server is down | PARTLY | UDP cannot replay them; importing `wsjtx_log.adi` merges them (documented, checked) |

## UI (U)

| # | Finding | Verdict | Fix |
|---|---|---|---|
| U1 | Rig buttons enabled with no rig address; tune errors blamed the radio | CONFIRMED | Disabled with the reason; three distinct errors |
| U2 | "Failed to fetch" shown raw | CONFIRMED | "Could not reach the w1giv server. Nothing was saved." |
| U3 | Calendar flooded with satellite passes | CONFIRMED | One item per day, end of predictions marked |
| U4 | Phone tables hid the status column | CONFIRMED | Low-value columns hidden below 820 px |
| U5 | Spots list unbounded | CONFIRMED | 50 rows and Show more; solar first on phone |
| U6 | "Entity (291)" instead of a name | CONFIRMED | Names from the cty data |
| U7 to U15 | Wording, labels, plurals, layout details | CONFIRMED | Each fixed (see commit) |
| U16 | New rig-safety results not shown | CONFIRMED | Previous channel contents, busy and TX-hold states shown |

## Counts

Six auditors, 81 findings (operations 11, maths 10, rig control 14, security 10, log and LoTW 20, UI 16), plus the
five earlier claims in the table above. Confirmed 74, partly 5 (M6, M10, S6, L18, L20), refuted 2 (O6, S5).
Fixed: all 74 confirmed and the narrower form of all 5 partly. Coverage: every feature module, every page at two
widths, the live proxy and the production container.

One mistake made during the fixing: the proxy admin password was printed into the session transcript while reading a
credentials file. It was rotated in the same session (new login works, old refused) and recorded in the house's
rotation log.
