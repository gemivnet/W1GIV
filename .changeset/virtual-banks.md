---
"w1giv": minor
---

Radio memories: virtual banks. A virtual bank is a named run of channels on a radio ("2 m repeaters" on 001-036), kept
by W1GIV; the same name on several radios is kept in the same order on each. Entries marked Heard or Worked come
first in every virtual bank, moving an entry moves it on every radio with that bank, a new entry goes at the end on the
radios ticked, a full bank names the unverified entry that could make room (a verified one is never taken out), and a
layout repacks a radio with 2 free channels per bank, shown before it is applied. On the Memories page: channels
grouped by virtual bank with up and down, a virtual bank editor ("Make from categories" makes them from what is on a
radio without moving anything), and "Add to virtual bank" on a selected entry.

Radio profiles: a radio can count channels from 0 and show the plain number while its banks are only blocks it steps
through (the IC-R7100's memories 000-899 in banks of 100).

Database schema 3: a new table, rigs_vbanks. The log is copied to backups/ before 3 first opens it.
