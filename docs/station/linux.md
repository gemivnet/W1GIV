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
curl -fsSLO https://github.com/gemivnet/W1GIV/releases/download/v$V/SHA256SUMS
curl -fsSLO https://github.com/gemivnet/W1GIV/releases/download/v$V/SHA256SUMS.sig
```

You are about to run the script as root, so check it first. Every release's `SHA256SUMS` is signed with the project's
Ed25519 key. The public half is below, and also in `station/src/release-key.ts` in the source. This needs OpenSSL 3
(Debian 12, Ubuntu 22.04 or newer):

```sh
cat > w1giv-release.pem <<'KEY'
-----BEGIN PUBLIC KEY-----
MCowBQYDK2VwAyEAX0D1c6i98KBA4BaHXkT+t2XVK1b8tw5MdC1hAHPf+0M=
-----END PUBLIC KEY-----
KEY
base64 -d SHA256SUMS.sig > SHA256SUMS.bin &&
openssl pkeyutl -verify -pubin -inkey w1giv-release.pem -rawin -in SHA256SUMS -sigfile SHA256SUMS.bin &&
grep ' install-station.sh$' SHA256SUMS | sha256sum -c -
```

Go on only if it prints `Signature Verified Successfully` and `install-station.sh: OK`:

```sh
sudo sh install-station.sh --server http://192.0.2.10:8080 --code ABCD-EFGH --version $V
```

It installs Docker if it is missing (from Docker's apt repository), puts `compose.yaml` and `.env` in
`/opt/w1giv-station`, pairs, and starts the container. Run it again to repair, or with a new `--code` to pair again.
The server lists the station under this computer's name (`W1GIV_STATION_NAME` in `.env`, read when it pairs).

The installer makes the same check of the release it installs. It runs only the image whose digest is in that
release's `station-images.txt`, which the signed `SHA256SUMS` covers, and writes it to `.env` as
`W1GIV_IMAGE_DIGEST`. A release without `station-images.txt` (made before this check existed) is refused.

Then, on the server's **Rigs** page, give the radio this computer's address with port 4532 (for example
`shack-pc.lan:4532`): the container publishes rigctld there so the server can reach the radio. See
[Radios](radios.md).

## Who can reach rigctld

rigctld has no login and can key the radio. The container publishes its port 4532 on all of this computer's
addresses. Ports that Docker publishes
[bypass ufw](https://docs.docker.com/engine/network/packet-filtering-firewalls/), so a ufw rule does not close them.
Two things do:

- `W1GIV_RIGCTLD_BIND` in `/opt/w1giv-station/.env` publishes the port on one address only, for example
  `W1GIV_RIGCTLD_BIND=192.0.2.20`. Use the address your server connects to, then run `docker compose up -d` in
  `/opt/w1giv-station`. This limits which of this computer's networks reach rigctld, not which computers on them.
- Rules in Docker's `DOCKER-USER` chain limit who may connect, for example to the server's address only.

The container gets the host's `/dev`, but may only open sound devices and USB serial ports (`ttyUSB`, `ttyACM`), so
the radio can come and go with its power. Its state is in `/var/lib/w1giv-station`; WSJT-X's settings in the
`w1giv-station-home` volume.

## Updates

The container cannot replace itself. When the server runs a newer release and the station is idle, the app writes
the version it wants to `/var/lib/w1giv-station/desired-version`. A systemd path unit the installer added
(`w1giv-station-update.path`) sees it, checks it is a plain version number, checks that release's signature and takes
its image digest, sets both in `.env`, pulls and recreates the container. A release that does not check out, or cannot
be downloaded, changes nothing; `journalctl -u w1giv-station-update` says why. If the pull fails, the running version
stays and the app asks again later. If the new container is not still running 30 seconds later, it goes back to the old
version and digest and does not try that version again.

A station installed before the signature check keeps its old updater until you run the new installer on it once.

## Seeing WSJT-X

You do not need to: the Digital page shows everything. To look at the virtual screen anyway, set `W1GIV_VNC=1` and
`W1GIV_VNC_PASSWORD` in `/opt/w1giv-station/.env`, add `- "5900:5900"` under `ports:` in `compose.yaml`, run
`docker compose up -d` there, and connect a VNC viewer to the station computer on port 5900. Keep that port on your
own network.

## Logs

```sh
cd /opt/w1giv-station && docker compose logs -f
```
