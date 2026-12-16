---
description: The control operator's duties when W1GIV keys the transmitter, and everything W1GIV does to keep the station inside the rules.
---

# Operating safely

!!! warning "You are the control operator"
    W1GIV can key your transmitter. It answers callers, calls CQ again after a contact and tunes the radio. You are the control operator and you are responsible for every transmission (47 CFR 97.103, 97.105). Use these features only while you are at a control point, watching and able to stop the station at once. Unattended operation is automatic control, which 47 CFR 97.221 allows for FT8 only on 6 m and up, in the HF segments it lists, and elsewhere only to answer a station that is itself under local or remote control (never on the 60 m channels). Calling CQ anywhere else on HF needs you at the control point. W1GIV does not check your license class unless you set it. This software comes with no warranty of any kind, and its authors are not liable for any damage or rule violation from its use (AGPL-3.0, sections 15 and 16).

The setup wizard asks you to read this once, and the first Call CQ from each browser asks you to promise:
"I will stay at this page while W1GIV calls CQ and answers. If I leave, I will press Stop CQ or Halt."

## What transmits without a click of its own

Nothing starts transmitting by itself. Once you have clicked, W1GIV carries on with what you asked:

| You did | W1GIV then | Until |
|---|---|---|
| Clicked a caller or a CQ | runs the exchange (WSJT-X's auto-sequencing), calls a station that does not answer the number of times in Tries | the contact ends, the tries run out, or you halt |
| Called CQ | answers the first station that replies, and calls CQ again after each contact | Stop CQ, Halt, a band or mode change, or nobody at a page (below) |
| Answered a station | switches to its late answer, if it answers within 5 minutes of our last call to it | you halt or call someone else |
| Changed band | presses the radio's tuner (auto-tune, below) | the tuner is done |

**Someone has to be at a page.** Calling CQ again is automatic control, so a CQ run needs a W1GIV page that is
visible and was used (a click, a key, a scroll) in the last 10 minutes. Without one for two and a half minutes the run
ends, and a CQ already enabled is halted. A page left open in a background tab does not count.

**Losing the server halts the station.** When the station app cannot reach the server for a minute while WSJT-X
runs, it presses Halt Tx in WSJT-X itself. A station under remote control must stop within 3 minutes of losing its
control link (47 CFR 97.213(b)).

**Halt always wins.** Halt TX on any page cancels everything planned (a queued answer, the next CQ, an auto-tune),
goes to every WSJT-X, and is sent again until WSJT-X reports transmit off. It never waits for the database.

## Rules W1GIV enforces

These follow US rules (47 CFR Part 97). W1GIV's built-in rule checks (60 m, power, license class, the Part 97 page) follow US rules only. Your own license and your country's rules apply, and they may forbid features that US rules allow.

- **Your license class.** Set it in the wizard or on Settings. WSJT-X then has Enable Tx turned off when its
  transmit frequency leaves your class's data segments, and a transmission that starts outside them is halted. Tune
  refuses a carrier outside your privileges. Not set, WSJT-X is not checked, and Tune goes by the FCC license data
  when you have it (`W1GIV_LICENSES_DIR`).
- **60 m** (97.303(h)): only the channels and the 5351.5 to 5366.5 kHz segment, power held to the ERP limit for a
  0 dBd antenna (`W1GIV_60M_GAIN_DBD` for another gain), any transmission against the rules halted.
- **Only stations that called.** A report, RR73 or 73 to a station that was not decoded calling us on this band in
  the last 10 minutes is halted as it starts, and a QSO logged with such a station is held for you to review.
- **SWR guard.** During every transmission the server reads the radio's SWR: a warning at 2, transmit stopped at 3
  (both settable on Digital).

## Tune and auto-tune

**Tune** (Tune and SWR page) keys a short, low-power carrier on the active radio to read SWR, power and ALC, then puts
the radio's frequency, mode and power back. It refuses while the radio transmits and stops WSJT-X's auto TX first.
Where FM or AM would leave the phone segments it sends a plain carrier instead. Listen first: pick a clear frequency
before you press it.

**Auto-tune** presses the radio's own TUNE button 3 seconds after WSJT-X moves to another band (HF and 6 m), so the
tuner matches the new band. Its carrier goes out on WSJT-X's dial frequency, the low edge of the FT8 sub-band, for
the few seconds the tuner takes. It never runs on 60 m, on a voice frequency, or in WSPR and FST4W (whose band
hopping runs unattended), and a Halt cancels it. Turn it off on the Tune and SWR page if you would rather tune by hand.

## More power for a repeated report

When a station has not copied your report, W1GIV can double the power (up to 50 W, 40 to 10 m) for the repeat and put
it back when the contact ends. A checkbox on Digital turns it off. It never raises the power on 60 m.
