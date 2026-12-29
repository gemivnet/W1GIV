---
"w1giv": patch
---

Station app: after losing the server, Halt Tx is tried again until the button was really pressed (it counted as done when no WSJT-X window was found), and a hung or failed look at the running programs no longer holds it back.

Station app: a radio that did not confirm it went back to receive is sent the unkey again every few seconds until it does.

Station app: a picture that cannot be played no longer keys the radio first.

Station app: a restart of WSJT-X takes PTT off after closing it, as Start WSJT-X does.
