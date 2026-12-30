---
"w1giv": patch
---

Programs that only claim to be WSJT-X can do less: Enable Tx and the tuner are not pressed while two computers send as WSJT-X, the radio's own dial decides whether a band change is real, Halt goes to every sender heard in the last 10 minutes, a flood of contacts or decodes no longer fills the log, and an answer is not replied to when nobody has used a page or WSJT-X lately. Two computers of your own: name each address in W1GIV_WSJTX_ALLOW. Satellite tracking sets only uplinks on the satellite segments (not AO-7 mode B on 432 MHz), says so when it does not, and keeps the frequencies a pass was started with. Reload pages left open: an old page no longer counts as somebody being there, and a CQ run would end. Halt also stops an Enable Tx that comes on up to 5 seconds later because the press was still on its way, and a server clock set back by more than 2 seconds halts everything.
