---
"w1giv": patch
---

Radio memories: the CHIRP CSV export writes each channel's power in watts ("5W", "0.125W") from the radio's power list,
where it wrote the level name ("HIGH"), which CHIRP refuses, dropping every row. A CHIRP CSV read into a radio maps its
watts back to the radio's nearest level.
