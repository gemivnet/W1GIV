---
description: What runs where in a W1GIV station, from the browser to the radio, and what talks to LoTW, QRZ, Club Log, HamQTH and World Radio League.
---

# How it works

```mermaid
flowchart LR
  B[Browser<br>any device on your network] -- HTTP --> S[W1GIV server<br>Docker]
  S -- nightly and on demand --> L[LoTW, QRZ Logbook, Club Log, HamQTH, World Radio League]
  S -- spots, solar, satellites --> F[Public feeds]
  A[Station app] -- pairing token, HTTPS or HTTP --> S
  W[WSJT-X] -- UDP 2237 --> S
  A -- starts, sets up, presses --> W
  A -- starts, watches --> R[rigctld]
  W -- CAT --> R
  R -- USB serial --> X[Radio]
  W -- USB audio --> X
  S -. tunes, reads meters .-> R
  subgraph Station computer, beside the radio
    A
    W
    R
  end
```

**The server** holds the log (SQLite), the LoTW certificate, your settings and the web app. It talks to LoTW, QRZ and
Club Log, follows the public feeds (DX cluster, POTA, solar, satellite elements, the eCFR's Part 97) and listens for
WSJT-X on UDP port 2237.

**WSJT-X** decodes and transmits FT8 and its relatives. Its UDP link reports every decode to the server, and takes
the server's answers: answer this caller, send this message, halt. The Digital page drives all of it, so you never
need to touch the WSJT-X window.

**The station app** (`w1giv-station`) runs on the computer beside the radio. It pairs with the server once and then
takes its settings from it. It:

- starts rigctld and WSJT-X when the radio's USB appears and stops them when it goes,
- writes WSJT-X's settings (only while WSJT-X is closed: it reads them only when it starts),
- watches rigctld and restarts it when it fails (a radio that is off is waited for, not restarted),
- presses what WSJT-X's UDP link cannot reach: Enable Tx, Hold Tx Freq, Halt Tx and the Tx frequency (UI Automation
  on Windows, AT-SPI on Linux),
- sets the transmit audio level, measures the receive noise, runs NanoVNA jobs,
- presses Halt Tx itself when it cannot reach the server for a minute while WSJT-X runs,
- updates itself to the server's version, only while the station is idle, and only from a release whose signed
  checksums match.

**rigctld** (hamlib) owns the radio's serial port. WSJT-X reaches the radio through it, and so does the server: Tune,
the band dropdown, the meters, memories, Doppler and the scanner all go through the same rigctld.

## What happens to a contact

1. You click a caller on the Digital page. The server sends WSJT-X a Reply; the station app makes sure Enable Tx is
   on; WSJT-X runs the exchange.
2. WSJT-X logs the QSO and tells the server over UDP. The server files it under the station profile whose call and
   grid match, or holds it on the Digital page if none does.
3. QRZ Logbook gets it about half a minute later, Club Log within minutes, LoTW (signed with your
   certificate), HamQTH and World Radio League with the nightly sync. The QSL comes back the same way.
