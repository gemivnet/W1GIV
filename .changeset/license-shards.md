---
"w1giv": patch
---

A callsign looked up in the local FCC license data no longer loads its whole file into memory: the first card check after a start takes about 5 seconds instead of 25 with a log of a few thousand contacts, and the Rust server gives freed memory back to the system every minute.
