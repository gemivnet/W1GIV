---
description: Install the W1GIV server with Docker Compose, then let the setup wizard take you through your station, LoTW, the certificate and the station computer.
---

# Quick start

You need a computer that stays on, with Docker and Docker Compose (a home server, a NAS, any 64-bit Linux computer:
the images are built for amd64 and arm64), on the same private network as the computer beside your radio.

!!! warning "Before you transmit with it"
    W1GIV can key your transmitter. You are the control operator and you are responsible for every transmission.
    Read [Operating safely](../operating/safety.md) first. W1GIV has no login: keep it on your own network and never
    forward its port from your router.

## 1. Start the server

Make a folder, put the release's `compose.yaml` and `env.example` in it, and start it:

```sh
mkdir w1giv && cd w1giv
V=1.0.0   # the newest release: https://github.com/gemivnet/W1GIV/releases/latest
curl -fsSLO https://github.com/gemivnet/W1GIV/releases/download/v$V/compose.yaml
curl -fsSL -o .env https://github.com/gemivnet/W1GIV/releases/download/v$V/env.example
nano .env      # your time zone; nothing else is needed yet
docker compose up -d
```

The image is `ghcr.io/gemivnet/w1giv`, for amd64 and arm64. It keeps everything in the Docker volume `w1giv-data`.

## 2. Open it

Browse to `http://<that computer>:8080`. A new server opens the setup steps by itself. Each step is saved as you go,
and the page can be left and picked up again.

1. **Before you transmit.** The control operator warning, your license class (W1GIV then keeps WSJT-X inside your
   privileges) and whether to report what you decode to PSK Reporter (off unless you tick it).
2. **Your station.** Call sign, a name for the place and its 6-character grid. Every QSO belongs to one station
   profile, by the grid it was made from.
3. **Logbook of The World login.** Your LoTW website user and password, with a Test button. W1GIV downloads every QSO
   and QSL each night.
4. **LoTW certificate.** To upload, W1GIV signs with your LoTW certificate. Upload the `.p12` backup TQSL made on
   another computer, or make a new request here and install the `.tq6` ARRL emails back.
5. **Station computer.** A pairing code for the program on the computer beside the radio:
   [Windows](../station/windows.md) or [Linux](../station/linux.md).
6. **QRZ, Club Log, HamQTH and World Radio League** (optional).

Then one step outside the wizard: on the **Rigs** page, give the radio the station computer's address with port 4532
(for example `shack-pc.lan:4532`), so the server can reach the radio for Tune, the meters and the transmit level
([Radios](../station/radios.md)).

Everything can be changed later on Settings, Station Profiles and Station Computer. Settings you set in `.env` win
over the web app and show there as "set by the environment" ([Configuration](../configuration.md)).

## 3. Your old log

Import your old log (ADIF from any logger) on the Logbook page, or from the command line:

```sh
docker compose cp old-log.adi w1giv:/data/old-log.adi
docker compose exec w1giv w1giv import /data/old-log.adi
```

LoTW's copy comes down with the first sync and merges with it, one row per contact.

## Next

- [How it works](how-it-works.md): what runs where.
- [Upgrading and backups](../upgrading.md): change `W1GIV_VERSION` in `.env`, `docker compose up -d`.
