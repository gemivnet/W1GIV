---
description: Which WSJT-X settings the W1GIV station app writes, why each one matters, and which buttons it presses.
---

# What the station app sets in WSJT-X

WSJT-X reads its settings file only when it starts and writes it back when it closes, so the station app changes it
only while WSJT-X is closed: when it starts WSJT-X itself, or, if WSJT-X was already open (or a setting changed on the
server), by closing and starting WSJT-X once the station is idle (nothing sent for 30 minutes). Until then the Station
Computer page says which settings wait. Every other line of the file is left as it was,
and the first change keeps a copy beside it, `WSJT-X.ini.before-w1giv-station`.

| Setting | Value | Why |
|---|---|---|
| Radio | Hamlib NET rigctl at `127.0.0.1:<port>` | WSJT-X and the server share one rigctld, which owns the serial port |
| PTT method | CAT | keyed through rigctld, no separate PTT line |
| Mode | Data | the radio uses its data mode and its USB audio input |
| Accept UDP requests | on | the server answers callers, sends messages and halts through it |
| UDP Server, port | the server's address, 2237 | where decodes, status and logged QSOs go |
| My Call, My Grid | from your station profile | |
| Audio in and out | the radio's sound device, mono | |
| PSK Reporter | off in WSJT-X | W1GIV reports your decodes itself when you turn that on, so the switch is in the Heard by card on the Digital page |
| Log automatically, without asking | on | the server files each QSO under the right station profile |
| Auto Seq, RR73, Hold Tx Freq | on | the exchange runs by itself; answers go out on the clear spot you chose |

## What it presses

Some of WSJT-X's controls cannot be reached over its UDP link. The station app works them the way you would with a
mouse (UI Automation on Windows, AT-SPI on Linux). On Windows, where each press pulls WSJT-X to the front, it gives
the focus straight back to whatever you were using:

- **Enable Tx**, when you answer a caller or call CQ from the Digital page,
- **Hold Tx Freq**, kept ticked so an answer does not jump onto the caller's frequency,
- **the Tx frequency**, when the server picks a clear spot,
- **Halt Tx**, when it loses the server for a minute while WSJT-X runs.

## Things worth knowing about WSJT-X

- With Hold Tx Freq ticked, every UDP Reply turns Enable Tx on. W1GIV never sends one it does not mean to transmit.
- Any Reply, button click or Tx frequency change that reaches WSJT-X while it transmits restarts that transmission
  with the new message. So nothing answers another station while a report or RR73 is going out or is next: a click
  then is queued until the contact is over.
- WSJT-X's Status message reports the message sent last, until the next transmission starts. It never says what
  goes out next.
