---
"w1giv": patch
---

The Linux station installer and updater now run only an image listed in the release's signed checksums, the container
drops its capabilities, `W1GIV_RIGCTLD_BIND` limits where rigctld is published, and the build's package checks are
stricter. Run the new installer once on an existing Linux station.
