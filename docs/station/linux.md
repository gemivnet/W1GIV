---
description: Run the W1GIV station headless on Linux, WSJT-X on a virtual display in a container, with no monitor or desktop.
---

# Linux station computer (headless)

!!! note "Not yet proven on a radio"
    The headless station is built and tested in CI without a radio: WSJT-X decodes a simulated FT8 signal on the
    virtual display, reports it to the server and takes every press the station app makes (with Rig set to None, so
    nothing can key). It has not yet run a real radio. Report how it goes in an issue.

    Also unproven: a radio switched on after the container started. PulseAudio in the image finds sound cards when it
    starts (`module-detect`), with no hotplug, so if WSJT-X shows no radio audio after you power the radio on,
    restart the container with the radio already on (`cd /opt/w1giv-station && docker compose restart station`).

The image `ghcr.io/gemivnet/w1giv-station` holds the official WSJT-X 3.0.2 Linux build, hamlib's rigctld (the one
WSJT-X ships), a virtual X display (Xvfb), PulseAudio and the station app. It runs on any Debian or Ubuntu computer,
amd64 or arm64, with the radio's USB cable plugged in.

## Install

Make a pairing code on the server's Setup page, then on the station computer:

```sh
V=1.0.0   # the same version as your server
curl -fsSLO https://github.com/gemivnet/W1GIV/releases/download/v$V/install-station.sh
sudo sh install-station.sh --server http://192.0.2.10:8080 --code ABCD-EFGH --version $V
```

It installs Docker if it is missing (from Docker's apt repository), puts `compose.yaml` and `.env` in
`/opt/w1giv-station`, pairs, and starts the container. Run it again to repair, or with a new `--code` to pair again.
The server lists the station under this computer's name (`W1GIV_STATION_NAME` in `.env`, read when it pairs).

Then, on the server's **Rigs** page, give the radio this computer's address with port 4532 (for example
`shack-pc.lan:4532`): the container publishes rigctld there so the server can reach the radio. See
[Radios](radios.md).

The container gets the host's `/dev`, but may only open sound devices and USB serial ports (`ttyUSB`, `ttyACM`), so
the radio can come and go with its power. Its state is in `/var/lib/w1giv-station`; WSJT-X's settings in the
`w1giv-station-home` volume.

## Updates

The container cannot replace itself. When the server runs a newer release and the station is idle, the app writes
the version it wants to `/var/lib/w1giv-station/desired-version`. A systemd path unit the installer added
(`w1giv-station-update.path`) sees it, checks it is a plain version number, sets it in `.env`, pulls and recreates
the container. If the pull fails, or the new container is not still running 30 seconds later, it goes back to the old
version and does not try that version again.

## Seeing WSJT-X

You do not need to: the Digital page shows everything. To look at the virtual screen anyway, set `W1GIV_VNC=1` and
`W1GIV_VNC_PASSWORD` in `/opt/w1giv-station/.env`, add `- "5900:5900"` under `ports:` in `compose.yaml`, run
`docker compose up -d` there, and connect a VNC viewer to the station computer on port 5900. Keep that port on your
own network.

## Logs

```sh
cd /opt/w1giv-station && docker compose logs -f
```
