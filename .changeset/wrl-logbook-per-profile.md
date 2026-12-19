---
"w1giv": patch
---

World Radio League: each station profile gets a logbook of its own, named after it (one of that name already there is
used). With a single profile, the default or only logbook is used first, as before. A QSO whose profile changes moves
to the new logbook. The database layout changes (schema 6): the log is copied to `backups/` first.
