---
description: Put a radio on a small Linux computer running only rigctld, for rig control from W1GIV without a station app.
---

# Remote rigs: rigctld on a Raspberry Pi

For a radio you only want to tune and read (the scanner, memories, Doppler, the meters), a Raspberry Pi or any small
Debian computer beside it can run hamlib's `rigctld` alone. The server connects to it over your network; nothing else
of W1GIV runs there.

The kit is the [`pi/` folder](https://github.com/gemivnet/W1GIV/tree/main/pi) of the repository: list the radios in
`rigs.conf`, run `sudo ./setup.sh`, and it writes one systemd service per radio. Then put the Pi's address and port
(for example `shack-pi.local:4532`) in the radio's rigctld address on the Rigs page.

rigctld has no login: anyone who can reach its port can tune the radio. The server only accepts rigctld addresses on
a private network, and `setup.sh` can open the ports to the server's address alone (`ALLOW_FROM`).

For FT8 the radio's audio has to reach WSJT-X, so a station that operates digital modes uses the station app
([Windows](windows.md), [Linux](linux.md)) instead.
