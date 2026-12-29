---
"w1giv": patch
---

Station app: rigctld is never stopped or restarted while the radio may be keyed: a picture is ended, WSJT-X halted and the radio read back on receive first, also after WSJT-X was closed.

Station app (Windows): Halt Tx finds every WSJT-X window without listing programs, reads Enable Tx back, and a Halt that hung never presses later.

Station app: a version that did not install is not installed again at once after the restart, and less often after three tries.

Station app (TypeScript): a second station app for the same folder, this one or the Rust one, does not start.

Station app: before keying for a picture the playback device is opened, not only looked up.

Station app: a WSJT-X that quits while its settings wait, or after an error, is noticed too, and the radio unkeyed.
