---
description: Install the W1GIV station app on the Windows computer beside the radio, pair it with the server, and let it run WSJT-X and rigctld.
---

# Windows station computer

The station app runs on the Windows 10 or 11 (64-bit) computer the radio's USB cable is plugged into.

## Install

1. On the server's Setup page (or Station Computer), make a **pairing code**.
2. Download `W1GIV-Station-Setup-<version>.exe` from the [release](https://github.com/gemivnet/W1GIV/releases/latest)
   that matches your server, and run it. No administrator rights are needed: it installs for your Windows user.
3. Read and accept the control operator notice, then enter the server's address (`http://192.0.2.10:8080`, with
   your server's address) and the pairing code.
4. If WSJT-X is not installed, tick **Download and install WSJT-X 3.0.2**: the setup fetches the official installer
   from WSJT-X's GitHub release, checks its SHA-256 and runs it for you to click through.

The installer is not code-signed, so Windows SmartScreen may warn about it. To check it is the one the release
published, compare its hash with `SHA256SUMS` from the same release:

```powershell
Get-FileHash .\W1GIV-Station-Setup-1.0.0.exe -Algorithm SHA256
```

`SHA256SUMS` itself is signed (`SHA256SUMS.sig`, Ed25519); the public key is in
[`station/src/release-key.ts`](https://github.com/gemivnet/W1GIV/blob/main/station/src/release-key.ts).

## What it installs

| Where | What |
|---|---|
| `%LOCALAPPDATA%\Programs\W1GIV Station` | `w1giv-station.exe`, its PowerShell host `host.ps1`, the licences |
| `%ProgramData%\W1GIV Station` | the pairing (`pairing.json`) and `station.log` |
| Startup folder | "W1GIV Station": starts the app at logon under `conhost.exe --headless`, so there is no window to close by mistake. It runs as `w1giv-watch.exe`, which starts the app again if it crashes |
| Start menu | "W1GIV Station" opens this station's page on the server |

It runs in your own Windows session, not as a service, because pressing WSJT-X's buttons (UI Automation) needs the
desktop WSJT-X is on.

## Then

On the server's **Station Computer** page, pick the radio (hamlib model, serial port, baud rate, CI-V address) and the
sound devices. With one candidate of each, it picks them itself. See [Radios](radios.md).

On the **Rigs** page, give the radio this computer's address with port 4532 (for example `shack-pc.lan:4532` or
`192.168.1.30:4532`), so the server reaches the radio through the station app, which passes rig commands on to its
rigctld. When Windows asks whether W1GIV Station may accept connections, allow it on private networks only. An install
from before this change allowed rigctld, not the app: if the Rigs page no longer reaches the radio after an update,
allow `w1giv-station.exe` once (Windows Security, Firewall, Allow an app), private networks only. See
[Radios](radios.md).

Turn the radio on: the app starts rigctld, writes WSJT-X's settings ([what it sets](wsjtx.md)) and starts WSJT-X.
Turn it off: it stops WSJT-X, then rigctld.

## Crashes, sleep and logoff

A second small process, `w1giv-watcher-...` (a copy of the program in the station's folder), watches the app. Until
that copy is made it runs from the program itself, and it stays there when no copy can be made. If the app ends or
stops responding for 5 seconds, it puts the radio back to receive, and it ends an app that hangs so that it is started
again. While an update's installer starts, with the radio on receive, it allows 60 seconds once. When the
folder does not take the copy, it goes to `%LOCALAPPDATA%\W1GIV Station Watch`. What the watch does is written to
`station.log`. When the app stops for any reason, rigctld keeps running but WSJT-X loses its radio link until the
app is back and starts it again.

A crashed app is started again (after 30 s, twice, then 2 min and twice 10 min; then not until the next logon). An
update that does not stay running for two minutes is put back to the version before, and that version is not installed
again. Windows is asked to stay awake while the station is on. If the computer sleeps or you log off all the same, the
radio is told to go back to receive first.

## Pairing again

For a new server, or after the station was unpaired: make a new code on the server, run the installer again and enter
the server's address and the code on its pairing page. Left empty, that page keeps the current pairing.

## Updates

When the server runs a newer release, the app updates itself, but only while the station is idle: WSJT-X is not
transmitting, Enable Tx is off, and nothing has gone out for 30 minutes. It downloads the installer from the GitHub
release (never from your server), checks it against `SHA256SUMS`, checks that file's signature against the key built
into the app, and runs it silently. rigctld keeps running through it; WSJT-X is closed and started again afterwards,
because its radio link goes through the app. To stop automatic updates, turn them off on the Station Computer page.

## Uninstall

Settings, Apps, "W1GIV Station". It removes the app, its shortcuts and `%ProgramData%\W1GIV Station`. WSJT-X stays,
with the settings it had; the app's first change to them kept a copy as `WSJT-X.ini.before-w1giv-station` beside
`%LOCALAPPDATA%\WSJT-X\WSJT-X.ini`.
